//! GPUI-free core of jcode mobile. A port of the Swift `JCodeKit` so the Rust
//! and Swift apps share one behavior spec. Nothing here touches UI; the Cloud SSH link
//! runs a private tokio runtime on its own thread, so it builds unchanged for Linux, macOS and iOS.

pub mod account_usage;
pub mod agents;
pub mod apple;
pub mod cloud;
mod cloud_direct;
pub mod cloud_login;
pub mod cloud_machine;
pub mod cloud_ssh;
pub mod connection;
pub mod crash;
pub mod credentials;
pub mod diagnostics;
pub mod display_text;
mod environments;
mod execution;
pub mod gateway;
pub mod git_info;
pub mod github;
pub mod glasses;
pub mod inline_html;
pub mod mobile_sync;
pub mod prefs;
pub mod routes;
pub mod ring_remote;
mod serving;
pub mod session;
pub mod startup_sessions;
pub mod timing;
pub mod todos;
pub mod transcript_cache;
pub mod voice;
pub mod wearables;

/// Source identity, not Apple's marketing version or build number.
pub const APP_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "-dev.", env!("JCODE_MOBILE_DEV_ID"));

/// The harness API client this core is built on.
pub use jcode_sdk;

pub use cloud::{Account, AccountStore};
pub use connection::{Config, Connection, Endpoint, Request, TransportFactory, Workspace};
pub use credentials::{CredentialStore, FileCredentialStore, ServerCredential};
pub use environments::{EnvironmentKind, EnvironmentState, ExecutionEnvironment};
pub use execution::{LOGIN_REFRESH_FAILED, VIDEO_UNSUPPORTED, continuity};
pub use gateway::{Gateway, PairPayload, PairResponse, parse_pair_uri};
pub use jcode_sdk::ApiEvent;
pub use prefs::{Prefs, PrefsStore};
pub use serving::{ServingRoute, SessionApiCost};
pub use session::{
    ConnectionOutput, ConnectionPhase, LocalIntent, Role, SessionImage, SessionState, ToolCall,
    ToolStatus, TranscriptEntry,
};
