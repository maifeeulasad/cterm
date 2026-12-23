//! `cterm send-input` — a thin CLI over the daemon's gRPC `Terminal.SendInput`.
//!
//! Writes bytes to a running execution's stdin. On a shim-wrapped shell this
//! lands in the human's live PTY as if they typed it (`\r` commits it); on a
//! `cterm execute`-started execution it goes to that process's stdin. Either
//! way, the execution id picks the target — find it with `cterm sessions` and
//! `cterm tail --no-replay` on the session's recent executions, or from the
//! `started` event of `cterm execute --json`.

use std::io::Read;

use cterm_proto::v1;
use cterm_proto::TerminalClient;
use tonic::metadata::MetadataValue;

use crate::auth::{self, SystemKeyring};
use crate::error::{CliError, CliResult};

fn msg(s: impl Into<String>) -> CliError {
    CliError::Msg(s.into())
}

const DEFAULT_ADDR: &str = "http://127.0.0.1:50051";

struct SendInputArgs {
    addr: String,
    execution: String,
    /// Bytes to send. When `None`, read stdin to EOF.
    data: Option<String>,
    /// Append `\r` after the text (default true). `--raw` disables it.
    carriage_return: bool,
}

pub fn run(args: &[String]) -> i32 {
    let parsed = match parse(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cterm send-input: {e}");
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
            eprintln!("cterm send-input: tokio runtime: {e}");
            return 1;
        }
    };

    match rt.block_on(send(parsed)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("cterm send-input: {e}");
            1
        }
    }
}

fn parse(args: &[String]) -> CliResult<SendInputArgs> {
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
    let mut data: Option<String> = None;
    let mut carriage_return = true;

    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--addr" => {
                addr = it
                    .next()
                    .cloned()
                    .ok_or_else(|| msg("--addr needs a value"))?
            }
            "--execution" | "--id" => {
                execution = Some(
                    it.next()
                        .cloned()
                        .ok_or_else(|| msg("--execution needs a value"))?,
                )
            }
            "--raw" => carriage_return = false,
            "-h" | "--help" => {
                print!("{}", usage());
                std::process::exit(0);
            }
            "--" => {
                let rest: Vec<String> = it.by_ref().cloned().collect();
                if !rest.is_empty() {
                    data = Some(rest.join(" "));
                }
            }
            other if other.starts_with("--") => {
                return Err(msg(format!("unknown flag '{other}'")));
            }
            other => {
                if execution.is_none() {
                    execution = Some(other.to_owned());
                } else if data.is_none() {
                    data = Some(other.to_owned());
                } else {
                    return Err(msg(
                        "too many positional arguments (expected: <EXEC-ID> [TEXT])",
                    ));
                }
            }
        }
    }

    let execution = execution.ok_or_else(|| msg("missing execution id"))?;

    Ok(SendInputArgs {
        addr,
        execution,
        data,
        carriage_return,
    })
}

async fn send(args: SendInputArgs) -> CliResult<i32> {
    let mut bytes: Vec<u8> = match args.data {
        Some(ref s) => s.clone().into_bytes(),
        None => {
            let mut buf = Vec::new();
            std::io::stdin()
                .read_to_end(&mut buf)
                .map_err(|e| msg(format!("read stdin: {e}")))?;
            buf
        }
    };
    if args.carriage_return {
        bytes.push(b'\r');
    }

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

    client
        .send_input(v1::SendInputRequest {
            execution: args.execution.clone(),
            data: bytes,
        })
        .await
        .map_err(|e| msg(format!("SendInput RPC: {e}")))?;

    Ok(0)
}

pub fn usage() -> String {
    "cterm send-input — write bytes to a running execution's stdin (Terminal.SendInput).

USAGE:
    cterm send-input [FLAGS] <EXECUTION-ID> [TEXT]
    echo TEXT | cterm send-input [FLAGS] <EXECUTION-ID>

ARGS:
    <EXECUTION-ID>    Target execution (find it in `cterm sessions` / `cterm tail`
                      or from the `started` event of `cterm execute --json`).
    [TEXT]            Optional text to send. Omit it (or pass --) to read stdin.

FLAGS:
    --execution <ID>  Alternative to the positional id (alias: --id).
    --addr <URL>      Daemon gRPC URL. Default: $CTERM_ADDR or http://127.0.0.1:50051.
    --raw             Do not append a trailing carriage return. Default is to
                      append `\\r`, which commits a line on a shim-wrapped shell
                      (matches what a human's Enter key would send).
    -h, --help        Show this help.

NOTES:
    On a shim-wrapped shell (a human opened `~/.cterm/bin/<shell>`), this writes
    into their live PTY — the text appears at their prompt and, with the default
    `\\r`, runs. Use `--raw` for partial input (e.g. injecting into a prompt
    that awaits a single keystroke without a newline).
"
    .to_owned()
}
