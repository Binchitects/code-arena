//! The model, through Arena's gateway (OpenAI's chat completions, streamed) or another provider that speaks it.

pub mod arguments;
pub mod fim;
mod gateway;
mod known;
pub mod limits;
pub mod metrics;
pub mod money;
pub mod overflow;
pub mod pictures;
pub mod providers;
pub mod route;
pub mod sampling;
mod sse;
mod textcalls;
pub mod thinking;
pub mod types;

pub use gateway::{Gateway, LlmError, ModelInfo};
pub use pictures::Sight;
pub use types::{Completion, Finish, Message, Quiet, Request, Role, Sink, Tally, Thinking, ToolCall, ToolDef, Usage};
