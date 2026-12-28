use serde_json::Value;
use zb_core::campaigns::CampaignError;
use zb_core::campaigns::{self};
use zb_core::store::Store;

use crate::httpd;
use crate::web::clamp_limit;
use crate::web::err_response;
use crate::web::path_segments;
use crate::web::q_i64;
use crate::web::QueryMap;
use crate::web::WebState;

fn error_response(err: CampaignError) -> httpd::Response {
    match err {
        CampaignError::Invalid(message) => err_response(400, message),
        CampaignError::Conflict(message) => err_response(409, message),
        CampaignError::NotFound(message) => err_response(404, message),
        CampaignError::UnsupportedApi(message) => err_response(409, message),
        CampaignError::Internal(message) => {
            eprintln!("zb serve: campaigns: {message}");
            err_response(500, "database error")
        }
    }
}

fn respond(result: Result<Value, CampaignError>, status: u16) -> httpd::Response {
    match result {
        Ok(value) => httpd::Response::json(status, &value),
        Err(err) => error_response(err),
    }
}

fn parse_body(body: &[u8]) -> Result<Value, httpd::Response> {
    if body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(body).map_err(|_| err_response(400, "invalid JSON body"))
}

fn pagination(query: &QueryMap) -> Result<(i64, i64), httpd::Response> {
    let limit = q_i64(query, "limit").map_err(|e| err_response(e.status, e.msg))?;
    let offset = q_i64(query, "offset").map_err(|e| err_response(e.status, e.msg))?;
    Ok((clamp_limit(limit), offset.unwrap_or(0).max(0)))
}

fn allowed(methods: &str) -> httpd::Response {
    err_response(405, "method not allowed").with_header("Allow", methods)
}

pub(crate) fn dispatch(
    st: &WebState,
    method: &str,
    seg: &[&str],
    query: &QueryMap,
    body: &[u8],
) -> Option<httpd::Response> {
    let store = Store::new(st.root.clone());
    let now = campaigns::utc_now();
    let campaign_route = seg.first() == Some(&"api")
        && matches!(
            seg.get(1).copied(),
            Some("campaigns" | "budgets" | "machines" | "requests")
        );
    if !campaign_route {
        return None;
    }
    let server_started_at = zb_core::util::parse_ts(&st.server_started_at).unwrap_or(now);
    if let Err(err) = campaigns::maybe_move_coordinator(&store, now, server_started_at) {
        return Some(error_response(err));
    }
    let response = match seg {
        ["api", "budgets"] => match method {
            "GET" => respond(campaigns::get_budgets(&store), 200),
            "POST" => match parse_body(body) {
                Ok(value) => respond(campaigns::set_budgets(&store, &value, now), 200),
                Err(response) => response,
            },
            _ => allowed("GET, POST"),
        },
        ["api", "campaigns"] => match method {
            "GET" => pagination(query).map_or_else(
                |e| e,
                |(limit, offset)| {
                    respond(campaigns::list_campaigns(&store, limit, offset, now), 200)
                },
            ),
            "POST" => match parse_body(body) {
                Ok(value) => respond(campaigns::create_campaign(&store, &value, now), 201),
                Err(response) => response,
            },
            _ => allowed("GET, POST"),
        },
        ["api", "campaigns", id] => match method {
            "GET" => respond(campaigns::get_campaign(&store, id, now), 200),
            "POST" => match parse_body(body) {
                Ok(value) => respond(campaigns::update_campaign(&store, id, &value), 200),
                Err(response) => response,
            },
            "DELETE" => match campaigns::delete_campaign(&store, id) {
                Ok(()) => httpd::Response::empty(204),
                Err(err) => error_response(err),
            },
            _ => allowed("GET, POST, DELETE"),
        },
        ["api", "campaigns", id, "start"] => match method {
            "POST" => respond(campaigns::start_campaign(&store, id, now), 200),
            _ => allowed("POST"),
        },
        ["api", "campaigns", id, "stop"] => match method {
            "POST" => match parse_body(body) {
                Ok(value) => respond(campaigns::stop_campaign(&store, id, &value, now), 200),
                Err(response) => response,
            },
            _ => allowed("POST"),
        },
        ["api", "campaigns", id, "resume"] => match method {
            "POST" => respond(campaigns::resume_campaign(&store, id, now), 200),
            _ => allowed("POST"),
        },
        ["api", "campaigns", id, "grants", grant, "revoke"] => match method {
            "POST" => match campaigns::revoke_grant(&store, id, grant) {
                Ok(()) => httpd::Response::empty(204),
                Err(err) => error_response(err),
            },
            _ => allowed("POST"),
        },
        ["api", "requests"] => match method {
            "GET" => {
                let status = query.get("status");
                pagination(query).map_or_else(
                    |e| e,
                    |(limit, offset)| {
                        respond(
                            campaigns::list_requests(&store, status, limit, offset, now),
                            200,
                        )
                    },
                )
            }
            _ => allowed("GET"),
        },
        ["api", "requests", id, "decision"] => match method {
            "POST" => match parse_body(body) {
                Ok(value) => respond(campaigns::decide_request(&store, id, &value, now), 200),
                Err(response) => response,
            },
            _ => allowed("POST"),
        },
        ["api", "machines"] => match method {
            "GET" => pagination(query).map_or_else(
                |e| e,
                |(limit, offset)| {
                    respond(campaigns::list_machines(&store, limit, offset, now), 200)
                },
            ),
            _ => allowed("GET"),
        },
        ["api", "machines", name] => match method {
            "POST" => match parse_body(body) {
                Ok(value) => respond(
                    campaigns::set_machine_auto_accept(&store, name, &value, now),
                    200,
                ),
                Err(response) => response,
            },
            _ => allowed("POST"),
        },
        _ => return None,
    };
    Some(response)
}

pub(crate) fn plugin_dispatch(
    st: &WebState,
    method: &str,
    path: &str,
    body: &[u8],
) -> httpd::Response {
    let store = Store::new(st.root.clone());
    let now = campaigns::utc_now();
    let server_started_at = zb_core::util::parse_ts(&st.server_started_at).unwrap_or(now);
    if let Err(err) = campaigns::maybe_move_coordinator(&store, now, server_started_at) {
        return error_response(err);
    }
    let owned = path_segments(path);
    let seg: Vec<&str> = owned.iter().map(String::as_str).collect();
    match seg.as_slice() {
        ["plugin", "check-in"] => match method {
            "POST" => match parse_body(body) {
                Ok(value) => respond(campaigns::plugin_check_in(&store, &value, now), 200),
                Err(response) => response,
            },
            _ => allowed("POST"),
        },
        ["plugin", "slots", slot] => match method {
            "PUT" => match parse_body(body) {
                Ok(value) => respond(campaigns::plugin_slot_put(&store, slot, &value, now), 200),
                Err(response) => response,
            },
            "DELETE" => match campaigns::plugin_slot_delete(&store, slot) {
                Ok(()) => httpd::Response::empty(204),
                Err(err) => error_response(err),
            },
            _ => allowed("PUT, DELETE"),
        },
        ["plugin", "requests", id] => match method {
            "PUT" => match parse_body(body) {
                Ok(value) => match campaigns::plugin_request_put_outcome(&store, id, &value, now) {
                    Ok(outcome) => {
                        if outcome.notify {
                            crate::discord::notify_in_background(st.discord.clone());
                        }
                        httpd::Response::json(200, &outcome.value)
                    }
                    Err(err) => error_response(err),
                },
                Err(response) => response,
            },
            "DELETE" => match campaigns::plugin_request_delete(&store, id) {
                Ok(()) => httpd::Response::empty(204),
                Err(err) => error_response(err),
            },
            _ => allowed("PUT, DELETE"),
        },
        _ => err_response(404, "not found"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;

    use serde_json::json;
    use zb_core::campaigns;
    use zb_core::store::Store;

    use crate::web::QueryMap;
    use crate::web::WebState;

    struct NoopExecutor;

    impl crate::mcp::ToolExecutor for NoopExecutor {
        fn run(
            &self,
            _tool_name: &str,
            _argv: &[String],
        ) -> Result<crate::mcp::ToolOutcome, String> {
            Ok(crate::mcp::ToolOutcome {
                code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct TempStore {
        root: PathBuf,
        store: Store,
    }

    impl TempStore {
        fn new() -> Self {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/zb-tests/server-campaigns")
                .join(format!(
                    "{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::SeqCst)
                ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let store = Store::new(dir.clone());
            store.init().unwrap();
            TempStore { root: dir, store }
        }
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn checkin(machine: &str, campaign: Option<&str>, sessions: Vec<Value>) -> Value {
        json!({
            "api": 1,
            "machine": machine,
            "boot_id": "b-1",
            "zb_version": zb_core::API_VERSION,
            "ready": {"workspace": true, "model": true, "context_watch": true},
            "campaign": campaign,
            "sessions": sessions,
            "slots": [],
            "findings": [],
            "quota_wait_until": null,
            "warnings": [],
            "applied": [],
        })
    }

    fn session(id: &str, role: &str) -> Value {
        json!({
            "session": id,
            "parent": null,
            "role": role,
            "state": "running",
            "counts": false,
            "tokens": {"input": 0, "output": 0, "reasoning": 0, "cache_read": 0, "cache_write": 0},
        })
    }

    fn setup(store: &Store) -> String {
        let now = campaigns::utc_now();
        campaigns::set_budgets(
            store,
            &json!({
                "fleet": {},
                "machines": {
                    "hunt-box-1": {"subagents": {"limit": 5}},
                    "hunt-box-2": {"subagents": {"limit": 5}},
                }
            }),
            now,
        )
        .unwrap();
        campaigns::plugin_check_in(store, &checkin("hunt-box-1", None, vec![]), now).unwrap();
        campaigns::plugin_check_in(store, &checkin("hunt-box-2", None, vec![]), now).unwrap();
        let created = campaigns::create_campaign(
            store,
            &json!({
                "programs": ["example-platform/example-program"],
                "instruction": "Move coordinator.",
                "coordinator_machine": "hunt-box-1",
            }),
            now,
        )
        .unwrap();
        let id = created["id"].as_str().unwrap().to_string();
        campaigns::start_campaign(store, &id, now).unwrap();
        id
    }

    fn make_coordinator_unhealthy(store: &Store, id: &str) {
        let now = campaigns::utc_now();
        let coord_session = session("ses_coord", "coordinator");
        campaigns::plugin_check_in(
            store,
            &checkin("hunt-box-1", Some(id), vec![coord_session.clone()]),
            now,
        )
        .unwrap();
        let old = zb_core::util::parse_ts("2020-01-01T00:00:00Z").unwrap();
        let mut bad = checkin("hunt-box-1", Some(id), vec![coord_session]);
        bad["ready"]["workspace"] = json!(false);
        campaigns::plugin_check_in(store, &bad, old).unwrap();
        campaigns::plugin_check_in(store, &checkin("hunt-box-2", Some(id), vec![]), now).unwrap();
    }

    #[test]
    fn server_dispatch_moves_coordinator_only_after_server_observed_ten_minutes() {
        let tmp = TempStore::new();
        let store = &tmp.store;
        let id = setup(store);
        make_coordinator_unhealthy(store, &id);

        let mut st = WebState::new(tmp.root.clone(), Arc::new(NoopExecutor));
        st.server_started_at = zb_core::util::utc_now();
        let response = dispatch(
            &st,
            "GET",
            &["api", "campaigns", &id],
            &QueryMap::default(),
            &[],
        )
        .unwrap();
        assert_eq!(response.status, 200);
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(
            body["campaign"]["coordinator_machine"],
            json!("hunt-box-1"),
            "server uptime under ten minutes does not move"
        );

        st.server_started_at = "2020-01-01T00:00:00Z".to_string();
        let response = dispatch(
            &st,
            "GET",
            &["api", "campaigns", &id],
            &QueryMap::default(),
            &[],
        )
        .unwrap();
        assert_eq!(response.status, 200);
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(
            body["campaign"]["coordinator_machine"],
            json!("hunt-box-2")
        );
    }

    #[test]
    fn server_plugin_routes_refuse_stale_coordinator_after_move() {
        let tmp = TempStore::new();
        let store = &tmp.store;
        let id = setup(store);
        make_coordinator_unhealthy(store, &id);

        let mut st = WebState::new(tmp.root.clone(), Arc::new(NoopExecutor));
        st.server_started_at = "2020-01-01T00:00:00Z".to_string();
        let body = serde_json::to_vec(&checkin("hunt-box-2", Some(&id), vec![])).unwrap();
        let response = plugin_dispatch(&st, "POST", "/plugin/check-in", &body);
        assert_eq!(response.status, 200);
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(
            body["campaign"]["assignment"],
            json!({"coordinator": true, "orchestrator": true})
        );

        let slot_body = serde_json::to_vec(&json!({
            "campaign": id,
            "machine": "hunt-box-1",
            "session": "ses_coord",
        }))
        .unwrap();
        let response = plugin_dispatch(&st, "PUT", "/plugin/slots/s-stale", &slot_body);
        assert_eq!(response.status, 200);
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(
            body,
            json!({"granted": false, "reason": "not_coordinator"})
        );

        let request_body = serde_json::to_vec(&json!({
            "campaign": id,
            "machine": "hunt-box-1",
            "boot_id": "b-1",
            "session": "ses_coord",
            "kind": "needs_you",
            "detail": "stale",
        }))
        .unwrap();
        let response = plugin_dispatch(
            &st,
            "PUT",
            "/plugin/requests/r-hunt-box-1-stale",
            &request_body,
        );
        assert_eq!(response.status, 409);
    }
}
