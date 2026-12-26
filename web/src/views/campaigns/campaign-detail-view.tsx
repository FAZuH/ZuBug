// /campaigns/{id}: the campaign's fields, its actions and its detail.
import { useEffect, useState, type FormEvent } from "react";

import { InlineConfirm } from "@/components/inline-confirm";
import { ErrorAlert, LoadingRows, ViewTitle } from "@/components/shared";
import { Badge } from "@/components/ui/badge";
import { Button, buttonVariants } from "@/components/ui/button";
import {
  discardCampaign,
  loadMachines,
  loadProgramOptions,
  resumeCampaign,
  revokeGrant,
  startCampaign,
  stopCampaign,
  updateCampaign,
} from "@/lib/campaigns-api";
import {
  CAMPAIGN_STATUS_LABELS,
  campaignButtons,
  campaignFormOf,
  parseCampaignChanges,
  parseCampaignForm,
  type Campaign,
  type CampaignDetail,
  type CampaignFormDraft,
  type CampaignStatus,
  type ProgramOption,
} from "@/lib/campaigns";
import { Link, navigate } from "@/lib/router";
import { cn } from "@/lib/utils";
import { CampaignFields } from "./campaign-form";
import { CampaignDetailInfo } from "./campaign-detail-info";
import { campaignDetailStore, campaignsStore, useCampaignDetail } from "./data";

function statusClass(status: CampaignStatus): string {
  switch (status) {
    case "running":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-300";
    case "prepared":
      return "border-amber-500/40 bg-amber-500/15 text-amber-300";
    case "stopped":
      return "border-red-500/40 bg-red-500/15 text-red-300";
    default:
      return "border-zinc-600/60 bg-zinc-500/10 text-muted-foreground";
  }
}

function refreshCampaign(id: string) {
  void campaignDetailStore(id).refresh();
  void campaignsStore.refresh();
}

function CampaignEditor({ campaign }: { campaign: Campaign }) {
  const [draft, setDraft] = useState<CampaignFormDraft>(() => campaignFormOf(campaign));
  const [programs, setPrograms] = useState<ProgramOption[] | null>(null);
  const [machines, setMachines] = useState<string[] | null>(null);
  const [optionsError, setOptionsError] = useState("");
  const [optionsTick, setOptionsTick] = useState(0);
  const [errors, setErrors] = useState<{ permissionTimeout?: string }>({});
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [saveError, setSaveError] = useState("");

  const buttons = campaignButtons(campaign.status, busy);
  const canChangeAssignment = buttons.canChangeAssignment;
  const canChangeFields = buttons.canChangeFields;

  useEffect(() => {
    if (!canChangeAssignment) return;
    const ctrl = new AbortController();
    setOptionsError("");
    Promise.all([loadProgramOptions(ctrl.signal), loadMachines(ctrl.signal)]).then(
      ([programList, machineList]) => {
        if (ctrl.signal.aborted) return;
        setPrograms(programList);
        setMachines(machineList.map((machine) => machine.name));
      },
      (e) => {
        if (!ctrl.signal.aborted) setOptionsError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => ctrl.abort();
  }, [canChangeAssignment, optionsTick]);

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!buttons.save.visible) return;
    setSaved(false);
    setSaveError("");
    const parsed = campaign.status === "prepared" ? parseCampaignForm(draft) : parseCampaignChanges(draft);
    setErrors(parsed.errors);
    if (!parsed.value) return;
    setBusy(true);
    try {
      const result = await updateCampaign(campaign.id, parsed.value);
      if (result.kind === "ok") {
        if (result.campaign) setDraft(campaignFormOf(result.campaign));
        setSaved(true);
      } else {
        setSaveError(result.message);
      }
      refreshCampaign(campaign.id);
    } finally {
      setBusy(false);
    }
  }

  return (
    <form noValidate onSubmit={save} className="max-w-3xl space-y-4 rounded-lg border bg-card p-5">
      {optionsError && canChangeAssignment && (
        <ErrorAlert title="Couldn't load programs or machines." onRetry={() => setOptionsTick((n) => n + 1)} />
      )}
      <CampaignFields
        draft={draft}
        onChange={(next) => {
          setDraft(next);
          setSaved(false);
          setSaveError("");
        }}
        errors={errors}
        canChangeFields={canChangeFields && !busy}
        canChangeAssignment={canChangeAssignment && !busy}
        programs={programs}
        machines={machines}
        assignment={{ programs: campaign.programs, coordinator: campaign.coordinator_machine ?? "" }}
      />
      {buttons.save.visible && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
          <Button type="submit" disabled={busy} className="max-sm:w-full pointer-coarse:min-h-11">
            {busy ? "Saving…" : "Save"}
          </Button>
          <p role="status" className="text-sm text-muted-foreground">
            {saved ? "Saved." : ""}
          </p>
        </div>
      )}
      {saveError && (
        <p role="alert" className="text-sm text-destructive">
          {saveError}
        </p>
      )}
    </form>
  );
}

function CampaignDetailBody({ detail }: { detail: CampaignDetail }) {
  const campaign = detail.campaign;
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<"stop" | "discard" | null>(null);
  const [revoking, setRevoking] = useState<string | null>(null);
  const [actionError, setActionError] = useState("");
  const buttons = campaignButtons(campaign.status, busy);

  async function runAction(run: () => Promise<{ kind: "ok" } | { kind: "failed"; message: string }>, after?: () => void) {
    setBusy(true);
    setActionError("");
    try {
      const result = await run();
      if (result.kind === "ok") {
        setConfirming(null);
        after?.();
      } else {
        setConfirming(null);
        setActionError(result.message);
      }
      refreshCampaign(campaign.id);
    } finally {
      setBusy(false);
    }
  }

  async function revoke(grantId: string) {
    setRevoking(grantId);
    setActionError("");
    try {
      const result = await revokeGrant(campaign.id, grantId);
      if (result.kind === "failed") setActionError(result.message);
      refreshCampaign(campaign.id);
    } finally {
      setRevoking(null);
    }
  }

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center gap-3">
        <Link
          to="/campaigns"
          className={cn(buttonVariants({ variant: "ghost", size: "sm" }), "-ml-2 text-muted-foreground hover:text-foreground pointer-coarse:min-h-11")}
        >
          ← Campaigns
        </Link>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          <ViewTitle>Campaign</ViewTitle>
          <Badge variant="outline" className={cn("font-mono text-[11px] whitespace-normal", statusClass(campaign.status))}>
            {CAMPAIGN_STATUS_LABELS[campaign.status]}
          </Badge>
          <span className="font-mono text-xs text-muted-foreground break-all">{campaign.id}</span>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {buttons.start.visible && (
            <Button
              type="button"
              disabled={buttons.start.disabled}
              onClick={() => void runAction(() => startCampaign(campaign.id))}
              className="pointer-coarse:min-h-11"
            >
              Start
            </Button>
          )}
          {buttons.resume.visible && (
            <Button
              type="button"
              disabled={buttons.resume.disabled}
              onClick={() => void runAction(() => resumeCampaign(campaign.id))}
              className="pointer-coarse:min-h-11"
            >
              Resume
            </Button>
          )}
          {buttons.stop.visible && !confirming && (
            <Button
              type="button"
              variant="destructive"
              disabled={buttons.stop.disabled}
              onClick={() => setConfirming("stop")}
              className="pointer-coarse:min-h-11"
            >
              Stop
            </Button>
          )}
          {buttons.discard.visible && !confirming && (
            <Button
              type="button"
              variant="outline"
              disabled={buttons.discard.disabled}
              onClick={() => setConfirming("discard")}
              className="pointer-coarse:min-h-11"
            >
              Discard
            </Button>
          )}
        </div>
      </div>

      {confirming === "stop" && (
        <InlineConfirm
          question="Stop this campaign now?"
          confirmLabel="Stop now"
          busy={busy}
          busyLabel="Stopping…"
          onConfirm={() => void runAction(() => stopCampaign(campaign.id))}
          onCancel={() => setConfirming(null)}
        />
      )}
      {confirming === "discard" && (
        <InlineConfirm
          question="Discard this prepared campaign?"
          confirmLabel="Discard"
          busy={busy}
          busyLabel="Discarding…"
          onConfirm={() => void runAction(() => discardCampaign(campaign.id), () => navigate("/campaigns"))}
          onCancel={() => setConfirming(null)}
        />
      )}

      {actionError && (
        <p role="alert" className="text-sm text-destructive">
          {actionError}
        </p>
      )}

      <CampaignEditor key={campaign.id} campaign={campaign} />

      <CampaignDetailInfo detail={detail} revoking={revoking} onRevoke={(grantId) => void revoke(grantId)} />
    </div>
  );
}

export function CampaignDetailView({ id }: { id: string }) {
  const detail = useCampaignDetail(id);

  if (detail.data === null && detail.error) {
    return (
      <div className="space-y-4">
        <ErrorAlert title="Couldn't load the campaign." onRetry={() => void campaignDetailStore(id).refresh()} />
      </div>
    );
  }

  if (detail.data === null) {
    return (
      <div className="space-y-4">
        <LoadingRows count={5} />
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {detail.error && (
        <p role="alert" className="text-sm text-destructive">
          {detail.error}
        </p>
      )}
      <CampaignDetailBody detail={detail.data} />
    </div>
  );
}
