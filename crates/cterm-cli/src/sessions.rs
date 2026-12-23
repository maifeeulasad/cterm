//! `cterm sessions` — list sessions the daemon knows about.
//!
//! Thin CLI wrapper over the daemon's `Terminal.ListSessions` RPC. Human
//! output is a one-session-per-line table (id, status, opened-at, title,
//! labels); `--json` emits an NDJSON row per session so agents can consume
//! it without parsing columns.

use cterm_proto::v1;
use cterm_proto::TerminalClient;
use tonic::metadata::MetadataValue;

use crate::auth::{self, SystemKeyring};
use crate::error::{CliError, CliResult};

fn msg(s: impl Into<String>) -> CliError {
    CliError::Msg(s.into())
}

const DEFAULT_ADDR: &str = "http://127.0.0.1:50051";

struct SessionsArgs {
    addr: String,
    json: bool,
}

pub fn run(args: &[String]) -> i32 {
    let parsed = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cterm sessions: {e}");
            eprintln!();
            eprintln!("{}", usage());
            return 2;
        }
    };

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cterm sessions: tokio runtime: {e}");
            return 1;
        }
    };

    match rt.block_on(list(parsed)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("cterm sessions: {e}");
            1
        }
    }
}

fn parse(args: &[String]) -> CliResult<SessionsArgs> {
    let mut addr = std::env::var("CTERM_ADDR")
        .ok()
        .map(|a| {
            if a.starts_with("http://") || a.starts_with("https://") {
                a
            } else {
                format!("http://{a}")
            }
        })
        .unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    let mut json = false;

    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--addr" => {
                addr = it
                    .next()
                    .cloned()
                    .ok_or_else(|| msg("--addr needs a value"))?
            }
            "--json" => json = true,
            "-h" | "--help" => {
                print!("{}", usage());
                std::process::exit(0);
            }
            other => return Err(msg(format!("unknown argument '{other}'"))),
        }
    }

    Ok(SessionsArgs { addr, json })
}

async fn list(args: SessionsArgs) -> CliResult<i32> {
    let channel = tonic::transport::Endpoint::from_shared(args.addr.clone())
        .map_err(|e| msg(format!("addr {}: {e}", args.addr)))?
        .connect()
        .await
        .map_err(|e| msg(format!("connect {}: {e}", args.addr)))?;

    let header: Option<MetadataValue<_>> = match auth::resolve_token(&SystemKeyring) {
        Some(t) => Some(
            format!("Bearer {t}")
                .parse()
                .map_err(|e| msg(format!("bearer token is not a valid header: {e}")))?,
        ),
        None => None,
    };
    let mut client =
        TerminalClient::with_interceptor(channel, move |mut req: tonic::Request<()>| {
            if let Some(h) = header.clone() {
                req.metadata_mut().insert("authorization", h);
            }
            Ok(req)
        });

    let resp = client
        .list_sessions(v1::ListSessionsRequest {})
        .await
        .map_err(|e| msg(format!("ListSessions RPC: {e}")))?
        .into_inner();

    if args.json {
        for s in &resp.sessions {
            let labels: serde_json::Value = s
                .labels
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect::<serde_json::Map<_, _>>()
                .into();
            let row = serde_json::json!({
                "id": s.id,
                "status": status_name(s.status),
                "opened_at": s.opened_at,
                "closed_at": s.closed_at,
                "shell": s.shell,
                "host": s.host.as_ref().map(|h| h.name.clone()).unwrap_or_default(),
                "title": s.title,
                "labels": labels,
            });
            println!("{row}");
        }
    } else if resp.sessions.is_empty() {
        println!("(no sessions)");
    } else {
        for s in &resp.sessions {
            let status = status_name(s.status);
            let mut line = format!("{}  {:<7}  {}", s.id, status, s.opened_at);
            if !s.title.is_empty() {
                line.push_str(&format!("  {}", s.title));
            }
            if !s.labels.is_empty() {
                let mut kvs: Vec<_> = s.labels.iter().collect();
                kvs.sort_by(|a, b| a.0.cmp(b.0));
                let tags: Vec<String> = kvs.iter().map(|(k, v)| format!("{k}={v}")).collect();
                line.push_str(&format!("  [{}]", tags.join(" ")));
            }
            println!("{line}");
        }
    }

    Ok(0)
}

fn status_name(k: i32) -> &'static str {
    match v1::session::Status::try_from(k).unwrap_or(v1::session::Status::Unspecified) {
        v1::session::Status::Unspecified => "unknown",
        v1::session::Status::Active => "active",
        v1::session::Status::Closed => "closed",
        v1::session::Status::Dropped => "dropped",
    }
}

pub fn usage() -> String {
    "cterm sessions — list sessions the daemon knows about (Terminal.ListSessions).

USAGE:
    cterm sessions [FLAGS]

FLAGS:
    --addr <URL>   Daemon gRPC URL. Default: $CTERM_ADDR or http://127.0.0.1:50051.
    --json         Emit one NDJSON row per session instead of the text table.
    -h, --help     Show this help.
"
    .to_owned()
}
