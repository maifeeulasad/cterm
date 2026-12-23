//! `cterm tail` — replay a stored execution and then follow it live if
//! still running.
//!
//! Thin CLI wrapper over the daemon's `Terminal.StreamExecution` RPC. By
//! default the server replays stored chunks before switching to the live
//! tail; `--no-replay` skips history and shows only new output. Output
//! formatting mirrors `cterm execute`: raw stdout/stderr by default, one
//! NDJSON event per line under `--json`.

use std::io::{self, Write};

use cterm_proto::v1;
use cterm_proto::TerminalClient;
use tonic::metadata::MetadataValue;

use crate::auth::{self, SystemKeyring};
use crate::error::{CliError, CliResult};

fn msg(s: impl Into<String>) -> CliError {
    CliError::Msg(s.into())
}

const DEFAULT_ADDR: &str = "http://127.0.0.1:50051";

struct TailArgs {
    addr: String,
    execution: String,
    replay: bool,
    json: bool,
    quiet: bool,
}

pub fn run(args: &[String]) -> i32 {
    let parsed = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cterm tail: {e}");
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
            eprintln!("cterm tail: tokio runtime: {e}");
            return 1;
        }
    };

    match rt.block_on(tail(parsed)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("cterm tail: {e}");
            1
        }
    }
}

fn parse(args: &[String]) -> CliResult<TailArgs> {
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
    let mut execution: Option<String> = None;
    let mut replay = true;
    let mut json = false;
    let mut quiet = false;

    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--addr" => {
                addr = it
                    .next()
                    .cloned()
                    .ok_or_else(|| msg("--addr needs a value"))?
            }
            "--execution" => {
                execution = Some(
                    it.next()
                        .cloned()
                        .ok_or_else(|| msg("--execution needs a value"))?,
                )
            }
            "--no-replay" => replay = false,
            "--json" => json = true,
            "--quiet" => quiet = true,
            "-h" | "--help" => {
                print!("{}", usage());
                std::process::exit(0);
            }
            other if other.starts_with("--") => {
                return Err(msg(format!("unknown flag '{other}'")));
            }
            other => {
                if execution.is_some() {
                    return Err(msg("only one execution id may be given"));
                }
                execution = Some(other.to_owned());
            }
        }
    }

    let execution = execution.ok_or_else(|| msg("missing execution id"))?;

    Ok(TailArgs {
        addr,
        execution,
        replay,
        json,
        quiet,
    })
}

async fn tail(args: TailArgs) -> CliResult<i32> {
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

    let request = v1::StreamExecutionRequest {
        execution: args.execution.clone(),
        replay: args.replay,
    };

    let mut stream = client
        .stream_execution(request)
        .await
        .map_err(|e| msg(format!("StreamExecution RPC: {e}")))?
        .into_inner();

    let stdout = io::stdout();
    let stderr = io::stderr();

    let mut last_status: Option<v1::Status> = None;

    while let Some(event) = stream
        .message()
        .await
        .map_err(|e| msg(format!("stream: {e}")))?
    {
        let Some(ev) = event.event else { continue };
        match ev {
            v1::execution_event::Event::Started(record) => {
                if args.json {
                    emit_json(
                        "started",
                        &serde_json::json!({
                            "execution": record.id,
                            "session": record.session,
                        }),
                    );
                } else if !args.quiet {
                    eprintln!(
                        "cterm: tailing execution {} in session {}",
                        record.id, record.session
                    );
                }
            }
            v1::execution_event::Event::Chunk(chunk) => {
                if args.quiet {
                    continue;
                }
                if args.json {
                    emit_json(
                        "chunk",
                        &serde_json::json!({
                            "kind": stream_kind_name(chunk.kind),
                            "seq": chunk.seq,
                            "at": chunk.at,
                            "data_b64": base64_encode(&chunk.data),
                        }),
                    );
                } else {
                    match v1::StreamKind::try_from(chunk.kind)
                        .unwrap_or(v1::StreamKind::Unspecified)
                    {
                        v1::StreamKind::Stderr => {
                            let mut h = stderr.lock();
                            let _ = h.write_all(&chunk.data);
                            let _ = h.flush();
                        }
                        _ => {
                            let mut h = stdout.lock();
                            let _ = h.write_all(&chunk.data);
                            let _ = h.flush();
                        }
                    }
                }
            }
            v1::execution_event::Event::Status(status) => {
                last_status = Some(status);
            }
        }
    }

    if let Some(status) = last_status.as_ref() {
        if args.json {
            emit_json("status", &status_json(status));
        } else if !args.quiet {
            eprintln!("cterm: {}", status_human(status));
        }
    }

    Ok(last_status.as_ref().map(exit_code_for).unwrap_or(0))
}

fn stream_kind_name(k: i32) -> &'static str {
    match v1::StreamKind::try_from(k).unwrap_or(v1::StreamKind::Unspecified) {
        v1::StreamKind::Stdin => "stdin",
        v1::StreamKind::Stdout => "stdout",
        v1::StreamKind::Stderr => "stderr",
        v1::StreamKind::Unspecified => "unspecified",
    }
}

fn status_json(s: &v1::Status) -> serde_json::Value {
    let kind = match v1::status::Kind::try_from(s.kind).unwrap_or(v1::status::Kind::Pending) {
        v1::status::Kind::Pending => "pending",
        v1::status::Kind::Running => "running",
        v1::status::Kind::Completed => "completed",
        v1::status::Kind::Interrupted => "interrupted",
        v1::status::Kind::Failed => "failed",
    };
    let mut o = serde_json::json!({ "kind": kind });
    let obj = o.as_object_mut().unwrap();
    if kind == "completed" {
        obj.insert("code".into(), s.code.into());
    }
    if kind == "interrupted" && s.has_signal {
        obj.insert("signal".into(), s.signal.into());
    }
    o
}

fn status_human(s: &v1::Status) -> String {
    match v1::status::Kind::try_from(s.kind).unwrap_or(v1::status::Kind::Pending) {
        v1::status::Kind::Pending => "status pending".into(),
        v1::status::Kind::Running => "status running".into(),
        v1::status::Kind::Completed => format!("exited with code {}", s.code),
        v1::status::Kind::Interrupted => {
            if s.has_signal {
                format!("interrupted by signal {}", s.signal)
            } else {
                "interrupted".into()
            }
        }
        v1::status::Kind::Failed => "failed to run".into(),
    }
}

fn exit_code_for(s: &v1::Status) -> i32 {
    match v1::status::Kind::try_from(s.kind).unwrap_or(v1::status::Kind::Pending) {
        v1::status::Kind::Completed => s.code,
        v1::status::Kind::Interrupted => {
            if s.has_signal {
                128 + s.signal
            } else {
                130
            }
        }
        v1::status::Kind::Failed => 1,
        _ => 0,
    }
}

fn emit_json(kind: &str, payload: &serde_json::Value) {
    let line = serde_json::json!({ "event": kind, "payload": payload });
    println!("{line}");
}

fn base64_encode(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= data.len() {
        let b = &data[i..i + 3];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(A[((n >> 18) & 0x3f) as usize] as char);
        out.push(A[((n >> 12) & 0x3f) as usize] as char);
        out.push(A[((n >> 6) & 0x3f) as usize] as char);
        out.push(A[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = data.len() - i;
    if rem == 1 {
        let n = u32::from(data[i]) << 16;
        out.push(A[((n >> 18) & 0x3f) as usize] as char);
        out.push(A[((n >> 12) & 0x3f) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = (u32::from(data[i]) << 16) | (u32::from(data[i + 1]) << 8);
        out.push(A[((n >> 18) & 0x3f) as usize] as char);
        out.push(A[((n >> 12) & 0x3f) as usize] as char);
        out.push(A[((n >> 6) & 0x3f) as usize] as char);
        out.push('=');
    }
    out
}

pub fn usage() -> String {
    "cterm tail — replay a stored execution and then follow it live if still running.

USAGE:
    cterm tail [FLAGS] <EXECUTION-ID>

FLAGS:
    --execution <ID>  Execution id (alternative to the positional arg).
    --addr <URL>      Daemon gRPC URL. Default: $CTERM_ADDR or http://127.0.0.1:50051.
    --no-replay       Skip stored history; show only the live tail.
    --json            Emit NDJSON events on stdout (chunks base64 in data_b64).
    --quiet           Suppress chunk output; print only the final status on stderr.
    -h, --help        Show this help.

EXIT CODE:
    Mirrors the executed command when the stream ends on a terminal status:
    the process exit code on Completed, 128+signal on Interrupted (130 when the
    signal is unknown), 1 on Failed. If the execution is still running and the
    stream closes without a terminal status, exits 0.
"
    .to_owned()
}
