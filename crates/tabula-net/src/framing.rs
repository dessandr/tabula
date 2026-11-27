//! QUIC 스트림 위의 길이-접두 프레임 읽기/쓰기.
//!
//! `read_msg`는 취소 안전하지 않음 (프레임 중간에 future가 버려지면 스트림이 어긋남).
//! 그래서 서버·클라이언트 모두 읽기는 전용 태스크에서만 하고, `select!`에 직접 넣지 않음.

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tabula_proto::{decode_payload, encode_frame, frame_len};

pub async fn write_msg<T: Serialize>(send: &mut quinn::SendStream, msg: &T) -> Result<()> {
    let frame = encode_frame(msg)?;
    send.write_all(&frame).await.context("write frame")?;
    Ok(())
}

/// 다음 메시지를 읽음. 상대가 스트림을 깔끔하게 닫았으면 `Ok(None)`.
pub async fn read_msg<T: DeserializeOwned>(recv: &mut quinn::RecvStream) -> Result<Option<T>> {
    let mut header = [0u8; 4];
    match recv.read_exact(&mut header).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(e).context("read frame header"),
    }
    let n = frame_len(header)?;
    let mut buf = vec![0u8; n];
    recv.read_exact(&mut buf).await.context("read frame body")?;
    Ok(Some(decode_payload(&buf)?))
}
