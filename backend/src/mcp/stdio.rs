use std::io::{self, BufRead, Write};

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::{application::web_access::WebAccess, state::AppState};

use super::{
    handler::handle_message,
    protocol::{ERR_INVALID_REQUEST, ERR_PARSE_ERROR, JsonRpcResponse},
};

/// 로컬 `stdin`/`stdout`을 통해 줄 단위(NDJSON) JSON-RPC 2.0 MCP 루프를 실행합니다.
///
/// # Errors
/// 표준 입출력 읽기/쓰기에 실패하면 [`io::Error`]를 반환합니다.
pub async fn run_stdio(state: &AppState, access: &WebAccess) -> io::Result<()> {
    let max_line_bytes = max_stdio_line_bytes(state);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<io::Result<StdioFrame>>(8);

    std::thread::Builder::new()
        .name("knowledgeos-mcp-stdin".to_owned())
        .spawn(move || {
            let stdin = io::stdin();
            let mut locked = stdin.lock();
            loop {
                let mut raw = Vec::new();
                match read_bounded_line_sync(&mut locked, &mut raw, max_line_bytes) {
                    Ok(BoundedLine::Eof) => break,
                    Ok(BoundedLine::TooLarge) => {
                        if tx.blocking_send(Ok(StdioFrame::TooLarge)).is_err() {
                            break;
                        }
                    }
                    Ok(BoundedLine::Line) => {
                        if tx.blocking_send(Ok(StdioFrame::Line(raw))).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = tx.blocking_send(Err(error));
                        break;
                    }
                }
            }
        })?;

    while let Some(frame) = rx.recv().await {
        let maybe_resp = match frame? {
            StdioFrame::TooLarge => Some(JsonRpcResponse::error(
                Value::Null,
                ERR_INVALID_REQUEST,
                "MCP stdio message exceeds maximum allowed size",
            )),
            StdioFrame::Line(raw) => process_raw_line(state, access, &raw).await,
        };
        if let Some(response) = maybe_resp {
            let encoded = serde_json::to_vec(&response)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            tokio::task::spawn_blocking(move || -> io::Result<()> {
                let stdout = io::stdout();
                let mut locked = stdout.lock();
                locked.write_all(&encoded)?;
                locked.write_all(b"\n")?;
                locked.flush()
            })
            .await
            .map_err(io::Error::other)??;
        }
    }
    Ok(())
}

/// 임의의 비동기 버퍼 리더/라이터에서 MCP stdio 프로토콜을 처리합니다.
///
/// # Errors
/// 스트림 읽기/쓰기 중 I/O 오류가 발생하면 [`io::Error`]를 반환합니다.
pub async fn run_stdio_io<R, W>(
    state: &AppState,
    access: &WebAccess,
    mut reader: R,
    mut writer: W,
) -> io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let max_line_bytes = max_stdio_line_bytes(state);
    let mut raw_buf = Vec::new();
    loop {
        raw_buf.clear();
        match read_bounded_line_async(&mut reader, &mut raw_buf, max_line_bytes).await? {
            BoundedLine::Eof => break,
            BoundedLine::TooLarge => {
                let err = JsonRpcResponse::error(
                    Value::Null,
                    ERR_INVALID_REQUEST,
                    "MCP stdio message exceeds maximum allowed size",
                );
                write_json_line_async(&mut writer, &err).await?;
            }
            BoundedLine::Line => {
                if let Some(response) = process_raw_line(state, access, &raw_buf).await {
                    write_json_line_async(&mut writer, &response).await?;
                }
            }
        }
    }
    Ok(())
}

async fn process_raw_line(
    state: &AppState,
    access: &WebAccess,
    raw: &[u8],
) -> Option<JsonRpcResponse> {
    let line = match std::str::from_utf8(raw) {
        Ok(text) => text.trim(),
        Err(_) => {
            return Some(JsonRpcResponse::error(
                Value::Null,
                ERR_PARSE_ERROR,
                "MCP stdio message must be valid UTF-8",
            ));
        }
    };
    if line.is_empty() {
        return None;
    }
    let payload: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => {
            return Some(JsonRpcResponse::error(
                Value::Null,
                ERR_PARSE_ERROR,
                "malformed JSON payload",
            ));
        }
    };
    handle_message(state, access, payload).await
}

fn max_stdio_line_bytes(state: &AppState) -> usize {
    usize::try_from(state.config.max_markdown_bytes)
        .unwrap_or(usize::MAX)
        .saturating_mul(6)
        .saturating_add(64 * 1024)
}

enum StdioFrame {
    Line(Vec<u8>),
    TooLarge,
}

enum BoundedLine {
    Eof,
    Line,
    TooLarge,
}

fn read_bounded_line_sync<R: BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<BoundedLine> {
    let mut exceeded = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if out.is_empty() && !exceeded {
                return Ok(BoundedLine::Eof);
            }
            return Ok(if exceeded {
                BoundedLine::TooLarge
            } else {
                BoundedLine::Line
            });
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take = newline_pos.map_or(available.len(), |idx| idx + 1);
        if !exceeded {
            if out.len().saturating_add(take) > max_bytes {
                exceeded = true;
                out.clear();
            } else {
                out.extend_from_slice(&available[..take]);
            }
        }
        reader.consume(take);
        if newline_pos.is_some() {
            return Ok(if exceeded {
                BoundedLine::TooLarge
            } else {
                BoundedLine::Line
            });
        }
    }
}

async fn read_bounded_line_async<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<BoundedLine> {
    let mut exceeded = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if out.is_empty() && !exceeded {
                return Ok(BoundedLine::Eof);
            }
            return Ok(if exceeded {
                BoundedLine::TooLarge
            } else {
                BoundedLine::Line
            });
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take = newline_pos.map_or(available.len(), |idx| idx + 1);
        if !exceeded {
            if out.len().saturating_add(take) > max_bytes {
                exceeded = true;
                out.clear();
            } else {
                out.extend_from_slice(&available[..take]);
            }
        }
        reader.consume(take);
        if newline_pos.is_some() {
            return Ok(if exceeded {
                BoundedLine::TooLarge
            } else {
                BoundedLine::Line
            });
        }
    }
}

async fn write_json_line_async<W: AsyncWrite + Unpin>(
    writer: &mut W,
    response: &JsonRpcResponse,
) -> io::Result<()> {
    let encoded = serde_json::to_vec(response)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    writer.write_all(&encoded).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}
