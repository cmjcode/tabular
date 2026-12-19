//! Request stream tanpa UI: WebSocket dan Server-Sent Events. Sesi berjalan
//! di runtime tokio bersama dan berkomunikasi dengan UI lewat channel.

pub mod sse;

pub use sse::{SseEvent, SseParser};
