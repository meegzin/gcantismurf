//! Sinal de ban na FACEIT (TASK-014). Cliente sobre `HttpGet`; a chave fica no JS (cabeçalho).

pub mod client;

pub use client::{FaceitBan, FaceitClient, FaceitError, BASE_URL};
