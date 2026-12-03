//! # core/lsp/mod.rs — LSP（语言服务器协议）核心引擎模块
//!
//! 与 `core/mcp/` 平行：为 Agent 代码搜索、骨架提取与写盘实时编译自愈提供编译器级语义能力，
//! 严格遵循零安装包膨胀、懒启动、LRU 进程池封顶与无感降级原则。

pub mod client;
pub mod installer;
pub mod manager;
pub mod registry;
pub mod transport;
pub mod uri;

pub use client::{
    LspCallHierarchyEntry, LspClient, LspDiagnostic, LspDocumentSymbol, LspLocation,
    LspWorkspaceSymbol,
};
pub use installer::{install_language, uninstall_language, LspInstallProgressEvent};
pub use manager::{
    format_inline_error_diagnostics, ActiveLspInstanceView, LspManager, LspManagerState,
    LspProcessSeed,
};
pub use registry::{
    probe_language, resolve_server, validate_lsp_path, LanguageProbe, LspLanguage,
    LspPathValidation, ResolvedLspServer,
};
