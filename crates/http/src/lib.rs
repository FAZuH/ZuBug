//! The HTTP/1.1 client zb talks to servers with: URL parsing, verified TLS and
//! deadlines. It knows nothing of MCP, logins or saved tokens.

mod client;
mod stream;
mod url;

pub use client::{read_head, Head, HttpClient, HttpReply, Transfer};
pub use stream::{Deadline, DeadlineStream};
pub use url::{parse_origin, parse_origin_key, parse_url, HttpUrl, ServerOrigin};

#[cfg(test)]
mod tls_tests;
