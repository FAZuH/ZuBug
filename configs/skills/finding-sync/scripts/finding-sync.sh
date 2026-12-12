#!/usr/bin/env bash
# finding-sync: copy one ZuBug finding from a hunting host to this machine for
# review, and send FORM.md / NOTES.md edits back. Transport: ssh + rsync.
set -euo pipefail

STATE=.finding-sync
SUDO=0 SUDO_USER=''
TRACKED=(FORM.md NOTES.md)
SAFE_RE='^[A-Za-z0-9._/~+-]+$'
read -r -a SSH <<<"${FINDING_SYNC_SSH:-ssh -o BatchMode=yes}"

usage() {
  cat <<'USAGE'
Usage:
  finding-sync.sh pull <host> <finding-ref> --dest <dir> [options]
  finding-sync.sh push <dir> [--commit <message>] [--force] [--dry-run]
  finding-sync.sh status <dir>

pull options:
  --dest <dir>          local copy (default: $ZUBUG_REVIEW/<slug>); must not
                        sit inside a git work tree
  --remote-dir <dir>    finding directory on the host; skips `zb path`
  --remote-data <dir>   store root on the host, passed to `zb path --root`
  --remote-zb <cmd>     zb command on the host (default: zb, with
                        ~/.local/bin on PATH)
  --remote-sudo         the store is readable only through sudo: run the
                        remote commands as the finding directory's owner
                        (recorded in the state file for push and status)
  --full                copy the whole finding directory, not the review set
                        When the host finding has no git repo, the local copy
                        gets one (whitelist .gitignore, initial commit) so
                        review edits are tracked.
  --force               overwrite unpushed local edits to FORM.md / NOTES.md
  --dry-run             show what rsync would copy; write nothing

push options:
  --commit <message>    commit FORM.md / NOTES.md on the host after the copy
                        (only when the host's finding directory is a git repo)
  --force               push even if the host copy changed since the pull
  --dry-run             show what would be sent; change nothing

<host> is any ssh destination (an alias from ~/.ssh/config works).
Set FINDING_SYNC_SSH to replace the ssh command (default: ssh -o BatchMode=yes).
USAGE
}

die() { echo "finding-sync: $*" >&2; exit 1; }
safe() { [[ $2 =~ $SAFE_RE && $2 != *..* ]] || die "$1 has unsupported characters: $2"; }
remote() {
  local cmd=$1
  if [[ $SUDO -eq 1 ]]; then
    cmd="sudo -n ${SUDO_USER:+-u $SUDO_USER }bash -c $(printf %q "$cmd")"
  fi
  "${SSH[@]}" "$HOST" "$cmd"
}

# Expanded where it runs, locally or on the host.
# shellcheck disable=SC2016
hash_cmd='for f in FORM.md NOTES.md; do if [ -f "$f" ]; then sha256sum "$f"; else echo "- $f"; fi; done'
local_hashes() { (cd "$1" && eval "$hash_cmd"); }
remote_hashes() { remote "cd '$RDIR' && $hash_cmd"; }
hash_of() { awk -v f="$2" '$2 == f { print $1 }' <<<"$1"; }

read_state() {
  local dir=$1 key value
  [[ -f $dir/$STATE ]] || die "$dir/$STATE missing: pull this finding first"
  HOST='' RDIR='' S_FORM='' S_NOTES='' SYNCED_AT='' SUDO=0 SUDO_USER=''
  while IFS='=' read -r key value; do
    case $key in
      host) HOST=$value ;;
      remote_dir) RDIR=$value ;;
      FORM.md) S_FORM=$value ;;
      NOTES.md) S_NOTES=$value ;;
      remote_sudo) SUDO=$value ;;
      remote_user) SUDO_USER=$value ;;
      synced_at) SYNCED_AT=$value ;;
    esac
  done <"$dir/$STATE"
  [[ -n $HOST && -n $RDIR ]] || die "$dir/$STATE is incomplete"
  [[ $SUDO == 0 || $SUDO == 1 ]] || die "$dir/$STATE has a bad remote_sudo"
  [[ -z $SUDO_USER || $SUDO_USER =~ ^[A-Za-z0-9._-]+$ ]] || die "$dir/$STATE has a bad remote_user"
  safe host "$HOST"; safe "remote dir" "$RDIR"
}

write_state() {
  local dir=$1 hashes=$2
  {
    echo "host=$HOST"
    echo "remote_dir=$RDIR"
    echo "synced_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "FORM.md=$(hash_of "$hashes" FORM.md)"
    echo "NOTES.md=$(hash_of "$hashes" NOTES.md)"
    [[ $SUDO -eq 0 ]] || echo "remote_sudo=1"
    [[ -z $SUDO_USER ]] || echo "remote_user=$SUDO_USER"
  } >"$dir/$STATE"
}

local_edits() {
  local dir=$1 now f
  now=$(local_hashes "$dir")
  for f in "${TRACKED[@]}"; do
    local saved; [[ $f == FORM.md ]] && saved=$S_FORM || saved=$S_NOTES
    [[ $(hash_of "$now" "$f") == "$saved" ]] || echo "$f"
  done
}

cmd_pull() {
  [[ $# -ge 2 ]] || { usage; exit 2; }
  HOST=$1 REF=$2; shift 2
  local dest='' rdata='' rzb=zb full=0 force=0 dry=()
  while [[ $# -gt 0 ]]; do
    case $1 in
      --dest) dest=$2; shift 2 ;;
      --remote-dir) RDIR=$2; shift 2 ;;
      --remote-data) rdata=$2; shift 2 ;;
      --remote-zb) rzb=$2; shift 2 ;;
      --remote-sudo) SUDO=1; shift ;;
      --full) full=1; shift ;;
      --force) force=1; shift ;;
      --dry-run) dry=(-n -i); shift ;;
      *) die "unknown option: $1" ;;
    esac
  done
  safe host "$HOST"; safe "finding ref" "$REF"
  [[ $rzb =~ ^[A-Za-z0-9._/~+\ -]+$ ]] || die "--remote-zb has unsupported characters"

  if [[ -z ${RDIR:-} ]]; then
    local root=; [[ -n $rdata ]] && { safe "remote data" "$rdata"; root=" --root '$rdata'"; }
    RDIR=$(remote "PATH=\"\$HOME/.local/bin:\$PATH\" $rzb path --finding '$REF'$root") \
      || die "zb path failed on $HOST; pass --remote-data <store> or --remote-dir <dir>"
  fi
  safe "remote dir" "$RDIR"
  [[ $RDIR == /* ]] || die "remote dir must be absolute: $RDIR"
  if [[ $SUDO -eq 1 && -z $SUDO_USER ]]; then
    SUDO_USER=$(remote "stat -c %U '$RDIR'") || die "cannot read the owner of $RDIR on $HOST"
    [[ $SUDO_USER =~ ^[A-Za-z0-9._-]+$ ]] || die "unexpected owner: $SUDO_USER"
  fi
  local rsync_sudo=()
  [[ $SUDO -eq 0 ]] || rsync_sudo=(--rsync-path="sudo -n ${SUDO_USER:+-u $SUDO_USER }rsync")

  if [[ -z $dest ]]; then
    [[ -n ${ZUBUG_REVIEW:-} ]] || die "pass --dest <dir> or set ZUBUG_REVIEW"
    dest=$ZUBUG_REVIEW/${REF##*/}
  fi
  mkdir -p "$(dirname "$dest")"
  local parent; parent=$(cd "$(dirname "$dest")" && pwd)
  if git -C "$parent" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    die "$parent is inside a git work tree; finding data must stay out of repos"
  fi
  dest=$parent/$(basename "$dest")

  if [[ -f $dest/$STATE && $force -eq 0 ]]; then
    local host=$HOST rdir=$RDIR edits
    read_state "$dest"
    edits=$(local_edits "$dest")
    HOST=$host RDIR=$rdir
    [[ -z $edits ]] || die "unpushed local edits in: ${edits//$'\n'/ }; push them or rerun with --force"
  fi

  local filters
  if [[ $full -eq 1 ]]; then
    filters=(--exclude=/.git --exclude=/attachments/)
  else
    local video
    video=$(remote "readlink '$RDIR/POC.mp4' 2>/dev/null || true")
    filters=(--exclude=/.git --exclude=.git/ --exclude=node_modules/
      --exclude=/.scratch/work/
      --include=/finding.json --include=/FORM.md --include=/NOTES.md
      --include=/POC.mp4 --include=/.gitignore)
    if [[ -n $video ]]; then
      if [[ $video =~ $SAFE_RE && $video != /* && $video != *..* ]]; then
        filters+=("--include=/$video")
      else
        echo "finding-sync: skipping video, unexpected POC.mp4 target: $video" >&2
      fi
    fi
    filters+=('--include=/.scratch/*-evidence.zip' '--include=/.scratch/*-evidence.zip.sha256'
      '--include=/.scratch/*.md' '--include=/.scratch/*/*.md'
      '--include=/.scratch/*/*/*.md' '--include=/.scratch/*/*/*/*.md'
      '--include=*/' '--exclude=*' -m)
  fi

  mkdir -p "$dest"
  rsync -a "${dry[@]}" "${rsync_sudo[@]}" -e "${SSH[*]}" "${filters[@]}" "$HOST:$RDIR/" "$dest/"
  if remote "test -d '$RDIR/.git'"; then
    rsync -a --delete "${dry[@]}" "${rsync_sudo[@]}" -e "${SSH[*]}" "$HOST:$RDIR/.git/" "$dest/.git/"
  fi
  [[ ${#dry[@]} -eq 0 ]] || { echo "dry run: nothing written"; return; }

  if [[ ! -d $dest/.git ]]; then
    git -C "$dest" init -q
    if [[ ! -f $dest/.gitignore ]]; then
      printf '%s\n' '/*' '!/.gitignore' '!/FORM.md' '!/NOTES.md' '!/POC.mp4' >"$dest/.gitignore"
    fi
    git -C "$dest" add -A
    git -C "$dest" -c user.name=zubug -c user.email=zubug@localhost -c commit.gpgsign=false \
      commit -qm "mirror: initial pull from $HOST"
    echo "  git     initialized (host finding has no repo)"
  fi
  write_state "$dest" "$(local_hashes "$dest")"
  echo "pulled $HOST:$RDIR -> $dest"
  for f in FORM.md NOTES.md POC.mp4; do
    if [[ -e $dest/$f ]]; then echo "  ok      $f"; else echo "  missing $f"; fi
  done
  [[ -d $dest/.git ]] && git -C "$dest" log --oneline -5 2>/dev/null | sed 's/^/  log     /' || true
}

cmd_push() {
  [[ $# -ge 1 ]] || { usage; exit 2; }
  local dir=$1; shift
  local msg='' force=0 preview=0
  while [[ $# -gt 0 ]]; do
    case $1 in
      --commit) msg=$2; shift 2 ;;
      --force) force=1; shift ;;
      --dry-run) preview=1; shift ;;
      *) die "unknown option: $1" ;;
    esac
  done
  dir=$(cd "$dir" && pwd)
  read_state "$dir"

  local rsync_sudo=()
  [[ $SUDO -eq 0 ]] || rsync_sudo=(--rsync-path="sudo -n ${SUDO_USER:+-u $SUDO_USER }rsync")
  local changed; changed=$(local_edits "$dir")
  [[ -n $changed ]] || { echo "no local edits to FORM.md or NOTES.md"; return; }

  local rh f saved
  rh=$(remote_hashes)
  for f in "${TRACKED[@]}"; do
    [[ $f == FORM.md ]] && saved=$S_FORM || saved=$S_NOTES
    if [[ $(hash_of "$rh" "$f") != "$saved" && $force -eq 0 ]]; then
      die "$f changed on $HOST since the pull; pull --force to take theirs, or push --force to overwrite"
    fi
  done

  local files=(); for f in $changed; do files+=("$f"); done
  if [[ $preview -eq 1 ]]; then echo "would send: ${files[*]} -> $HOST:$RDIR/"; return; fi
  (cd "$dir" && rsync -a "${rsync_sudo[@]}" -e "${SSH[*]}" -- "${files[@]}" "$HOST:$RDIR/")

  if [[ -n $msg ]]; then
    [[ $msg =~ ^[A-Za-z0-9\ ._:,/\(\)-]+$ ]] || die "commit message has unsupported characters"
    if remote "test -d '$RDIR/.git'"; then
      remote "cd '$RDIR' && git add -- ${files[*]} && git -c user.name=zubug -c user.email=zubug@localhost -c commit.gpgsign=false commit -q -m '$msg' -- ${files[*]} && git log --oneline -1"
    else
      echo "finding-sync: $HOST:$RDIR is not a git repo; nothing committed" >&2
    fi
  fi
  write_state "$dir" "$(local_hashes "$dir")"
  echo "pushed ${files[*]} -> $HOST:$RDIR"
}

cmd_status() {
  [[ $# -eq 1 ]] || { usage; exit 2; }
  local dir; dir=$(cd "$1" && pwd)
  read_state "$dir"
  local rh f saved; rh=$(remote_hashes)
  echo "source: $HOST:$RDIR (last sync $SYNCED_AT)"
  for f in "${TRACKED[@]}"; do
    [[ $f == FORM.md ]] && saved=$S_FORM || saved=$S_NOTES
    local l r
    l=$([[ $(hash_of "$(local_hashes "$dir")" "$f") == "$saved" ]] && echo same || echo edited)
    r=$([[ $(hash_of "$rh" "$f") == "$saved" ]] && echo same || echo changed)
    printf '  %-9s local %-7s host %s\n' "$f" "$l" "$r"
  done
}

case ${1:-} in
  pull) shift; cmd_pull "$@" ;;
  push) shift; cmd_push "$@" ;;
  status) shift; cmd_status "$@" ;;
  -h|--help|help) usage ;;
  *) usage; exit 2 ;;
esac