//! The one outgoing request from `zb serve`: a Discord note that a request is
//! waiting, with a link and no request details.

use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use zb_core::util::os_error_text;
use zb_core::util::zb_err;
use zb_core::util::Res;
use zb_http::parse_origin;
use zb_http::parse_url;
use zb_http::read_head;
use zb_http::Deadline;
use zb_http::Head;
use zb_http::HttpClient;
use zb_http::HttpUrl;

const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_IN_FLIGHT: usize = 4;

pub struct DiscordNotifier {
    webhook: HttpUrl,
    link: String,
    in_flight: AtomicUsize,
}

fn read_webhook(path: &Path) -> Res<HttpUrl> {
    crate::auth::private_mode(path)?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {}", path.display(), os_error_text(&e)))?;
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| "webhook file is empty".to_string())?;
    parse_url(line).map_err(|_| "discord webhook URL is invalid".to_string())
}

/// Loads the notifier from the server's config. Anything missing or unusable
/// leaves notifications off; the URL never reaches a log line.
pub fn load_notifier(
    webhook_file: Option<&Path>,
    public_url: Option<&str>,
) -> Option<Arc<DiscordNotifier>> {
    let webhook_file = webhook_file?;
    let public_url = public_url?;
    let origin = match parse_origin(public_url) {
        Ok(origin) => origin,
        Err(_) => {
            eprintln!(
                "zb serve: warning: discord notifications disabled: server.origin is invalid"
            );
            return None;
        }
    };
    let webhook = match read_webhook(webhook_file) {
        Ok(webhook) => webhook,
        Err(error) => {
            eprintln!(
                "zb serve: warning: discord notifications disabled: {}",
                error
            );
            return None;
        }
    };
    let link = format!("{}/permissions", origin.normalized());
    Some(Arc::new(DiscordNotifier {
        webhook,
        link,
        in_flight: AtomicUsize::new(0),
    }))
}

impl DiscordNotifier {
    fn reserve_send(&self) -> bool {
        let mut current = self.in_flight.load(Ordering::Acquire);
        loop {
            if current >= MAX_IN_FLIGHT {
                return false;
            }
            match self.in_flight.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(next) => current = next,
            }
        }
    }

    pub fn notify_request_waiting(&self) -> Res<()> {
        let client = HttpClient::new(self.webhook.clone());
        let deadline = Deadline::new(NOTIFY_TIMEOUT);
        let mut stream = client.connect(deadline)?;
        let body = json!({"content": format!("A request is waiting\n{}", self.link)}).to_string();
        let headers = [("Content-Type", "application/json".to_string())];
        let head = Head {
            method: "POST",
            target: &self.webhook.path,
            bearer: None,
            accept: Some("application/json"),
            headers: &headers,
        };
        client.send(&mut stream, &head, Some(body.as_bytes()))?;
        let mut reader = BufReader::new(stream);
        let (status, _headers) = read_head(&mut reader)?;
        if !(200..300).contains(&status) {
            return zb_err(format!("discord webhook answered HTTP {status}"));
        }
        Ok(())
    }
}

struct InFlightGuard {
    notifier: Arc<DiscordNotifier>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.notifier.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Fires and forgets: a check-in or request response never waits on Discord.
/// At most `MAX_IN_FLIGHT` sends run at once; excess notifications are dropped
/// with a log line carrying no webhook URL.
pub fn notify_in_background(notifier: Option<Arc<DiscordNotifier>>) {
    let Some(notifier) = notifier else {
        return;
    };
    if !notifier.reserve_send() {
        eprintln!("zb serve: warning: discord notification dropped: too many sends in flight");
        return;
    }
    let sender = notifier.clone();
    let guard = InFlightGuard { notifier };
    if std::thread::Builder::new()
        .name("zb-discord".to_string())
        .spawn(move || {
            let _guard = guard;
            if sender.notify_request_waiting().is_err() {
                eprintln!("zb serve: warning: discord notification failed");
            }
        })
        .is_err()
    {
        eprintln!("zb serve: warning: discord notification dropped: worker thread could not start");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discord_in_flight_cap_bounds_sends_and_releases_on_drop() {
        let notifier = Arc::new(DiscordNotifier {
            webhook: parse_url("http://127.0.0.1:9/hook").unwrap(),
            link: "http://public.example/zb/permissions".to_string(),
            in_flight: AtomicUsize::new(0),
        });
        let mut guards = Vec::new();
        for _ in 0..MAX_IN_FLIGHT {
            assert!(notifier.reserve_send());
            guards.push(InFlightGuard {
                notifier: notifier.clone(),
            });
        }
        assert!(
            !notifier.reserve_send(),
            "a send past the in-flight cap is dropped"
        );
        assert_eq!(
            notifier.in_flight.load(Ordering::Acquire),
            MAX_IN_FLIGHT
        );
        drop(guards.pop());
        assert!(notifier.reserve_send());
        guards.push(InFlightGuard {
            notifier: notifier.clone(),
        });
        drop(guards);
        assert_eq!(notifier.in_flight.load(Ordering::Acquire), 0);
    }

    #[test]
    fn notify_in_background_drops_without_spawning_at_the_cap() {
        let notifier = Arc::new(DiscordNotifier {
            webhook: parse_url("http://127.0.0.1:9/hook").unwrap(),
            link: "http://public.example/zb/permissions".to_string(),
            in_flight: AtomicUsize::new(MAX_IN_FLIGHT),
        });
        notify_in_background(Some(notifier.clone()));
        assert_eq!(
            notifier.in_flight.load(Ordering::Acquire),
            MAX_IN_FLIGHT,
            "a dropped notification neither starts a worker nor changes the count"
        );
    }
}
