//! What a download of the web review page costs: no hash of a file the page
//! cannot write, and a budget of its own, against the real binary on loopback.

mod common;

use std::fs;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::net::TcpStream;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;
use std::time::Instant;

use common::*;
use serde_json::json;

const FILES: &str = "/api/files/finding/hackerone/acme/leak";
/// The server's limit of web downloads at one time.
const WEB_DOWNLOADS: usize = 32;

struct Web {
    serve: Serve,
    cookie: String,
    t: T,
    finding: PathBuf,
}

impl Web {
    fn start() -> Web {
        let t = T::new();
        t.init();
        t.program("hackerone/acme", &[]);
        t.zb_ok(&[
            "finding",
            "new",
            "hackerone/acme/leak",
            "--title",
            "Token leak",
            "--asset",
            "api.acme.com",
        ]);
        let finding = t.root.join("findings/hackerone/acme/leak");
        let serve = Serve::start(&t);
        let body = json!({"password": "correct horse battery staple"}).to_string();
        let setup = http_request(
            serve.port,
            "POST",
            "/api/auth/setup",
            &[("Content-Type", "application/json")],
            Some(body.as_bytes()),
        );
        let cookie = setup.header("set-cookie").expect("set-cookie");
        let cookie = cookie.split(';').next().unwrap().to_string();
        Web {
            serve,
            cookie,
            t,
            finding,
        }
    }

    fn get(&self, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
        let mut all = vec![("Cookie", self.cookie.as_str())];
        all.extend_from_slice(headers);
        let target = format!("{FILES}?path={path}");
        http_request(self.serve.port, "GET", &target, &all, None)
    }

    /// Replaced by rename, as zb writes a file.
    fn put_in_place(&self, path: &str, content: &[u8]) {
        let at = self.finding.join(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        let temp = self.t.tmp.join("new-content");
        fs::write(&temp, content).unwrap();
        fs::rename(temp, at).unwrap();
    }

    /// A download that reads the status line and then nothing more.
    fn stalled(&self, path: &str) -> (u16, BufReader<TcpStream>) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.serve.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            stream,
            "GET {FILES}?path={path} HTTP/1.1\r\nHost: 127.0.0.1\r\nCookie: {}\r\n\r\n",
            self.cookie
        )
        .unwrap();
        let mut reader = BufReader::new(stream);
        let mut status = String::new();
        reader.read_line(&mut status).unwrap();
        let status = status.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, reader)
    }
}

#[test]
fn a_file_the_page_cannot_write_is_not_hashed() {
    let web = Web::start();
    let binary = vec![0u8; 2 * 1024 * 1024];
    for (path, content) in [
        (".scratch/video/final.mp4", &b"0123456789"[..]),
        ("shot.png", b"0123456789"),
        ("blob.bin", &binary),
    ] {
        web.put_in_place(path, content);
        let first = web.get(path, &[]);
        let tag = first.header("etag").expect("etag").to_string();
        assert_eq!(first.body, content, "{path}");
        assert_ne!(tag, format!("\"{}\"", sha256_hex(content)), "{path}");
        assert!(tag.starts_with('"') && tag.ends_with('"'), "{tag}");

        let range = [("Range", "bytes=2-3"), ("If-Range", tag.as_str())];
        let part = web.get(path, &range);
        assert_eq!(part.status, 206, "{path}");
        assert_eq!(part.body, content[2..4], "{path}");
        assert_eq!(part.header("etag"), Some(tag.as_str()), "{path}");

        let mut other = content.to_vec();
        other[2] = b'x';
        web.put_in_place(path, &other);
        let again = web.get(path, &range);
        assert_eq!(again.status, 200, "{path}: the old version is gone");
        assert_eq!(again.body, other, "{path}");
        assert_ne!(again.header("etag"), Some(tag.as_str()), "{path}");
    }
}

#[test]
fn stalled_web_downloads_are_bounded_and_dropped() {
    let web = Web::start();
    fs::write(web.finding.join("NOTES.md"), "n\n").unwrap();
    let video = web.finding.join(".scratch/video/final.mp4");
    fs::create_dir_all(video.parent().unwrap()).unwrap();
    // Sparse, and more than the socket buffers hold.
    fs::File::create(&video)
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();

    let held: Vec<(u16, BufReader<TcpStream>)> = (0..WEB_DOWNLOADS)
        .map(|_| web.stalled(".scratch/video/final.mp4"))
        .collect();
    assert!(held.iter().all(|(status, _)| *status == 200));
    let started = Instant::now();
    assert_eq!(web.stalled(".scratch/video/final.mp4").0, 503);

    // Nothing else waits for them.
    let bearer = format!("Bearer {SERVE_TOKEN}");
    let file = http_request(
        web.serve.port,
        "GET",
        "/files/finding/hackerone/acme/leak?path=NOTES.md",
        &[("Authorization", &bearer)],
        None,
    );
    assert_eq!(file.status, 200, "{}", file.text());
    let listing = http_request(
        web.serve.port,
        "GET",
        FILES,
        &[("Cookie", &web.cookie)],
        None,
    );
    assert_eq!(listing.status, 200, "{}", listing.text());
    let origin = format!("http://127.0.0.1:{}", web.serve.port);
    let seen = format!("\"{}\"", sha256_hex(b"n\n"));
    let save = http_request(
        web.serve.port,
        "PUT",
        &format!("{FILES}?path=NOTES.md"),
        &[
            ("Cookie", &web.cookie),
            ("Origin", &origin),
            ("If-Match", &seen),
        ],
        Some(b"m\n"),
    );
    assert_eq!(save.status, 200, "{}", save.text());

    // A client that stops reading is cut off and gives its place back.
    loop {
        let one_byte = web.get(".scratch/video/final.mp4", &[("Range", "bytes=0-0")]);
        if one_byte.status == 206 {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "a stalled download still holds its place"
        );
        sleep(Duration::from_millis(500));
    }
    drop(held);
}
