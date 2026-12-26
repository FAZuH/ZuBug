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
