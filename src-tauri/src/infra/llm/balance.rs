//! # balance.rs — 模型平台官方余额查询服务与适配器抽象
//!
//! 为官方提供普通推理 API Key 余额接口的模型厂商（首期支持 DeepSeek、Kimi / Moonshot、
//! 小米 MiMo）提供统一的查询、解析与进程内短周期缓存服务。
//! 厂商支持的端点、白名单主机与充值链接统一由 `provider_presets.json` 声明，本模块按策略
//! 模式分发解析，确保跨端返回结构一致且不把第三方代理或订阅套餐 Key 误打到按量余额接口。
//!
//! ## Key Exports
//! - `BalanceQueryStatus` / `BalanceItemKind` / `BalanceDetailItem` / `BalanceCurrencyInfo` / `ProviderBalanceSnapshot`: 跨端余额快照契约
//! - `BalanceCacheState`: 进程内余额短周期内存缓存（托管于 Tauri State）
//! - `is_supported_balance_adapter()`: 校验 `provider_presets.json` 声明的适配器标识是否已实现
//! - `resolve_balance_target()`: 根据用户 Base URL 匹配官方余额目标端点
//! - `query_balance_by_credentials()`: 带缓存与脱敏错误分类的统一余额查询入口
//!
//! ## Dependencies
//! - Internal: `crate::infra::llm::api_client`, `crate::infra::llm::registry`
//! - External: `serde`, `serde_json`, `sha2`, `tokio`, `ts_rs`
//!
//! ## Constraints
//! - 严格按 `allowed_hosts` 精确匹配主机名，第三方中转代理与套餐专属域名（如 MiMo Token Plan / Kimi Coding）直接返回 `Unsupported`
//! - 任何日志、缓存键与错误提示中禁止出现明文 API Key

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::infra::llm::api_client::{build_utility_client, send_non_stream_and_read_with_timeout};
use crate::infra::llm::registry::{load_provider_presets, ProviderBalanceCapability};

/// 余额查询接口整体超时（秒）：余额属轻量辅助信息，短超时可防止网络抖动拖慢界面
const BALANCE_HTTP_TIMEOUT_SECS: u64 = 10;
/// 成功结果内存缓存有效期（秒）：兼顾实时性与防上游限流
const CACHE_TTL_OK_SECS: u64 = 60;
/// 失败结果短冷却时间（秒）：避免断网或鉴权失效时连续轰炸接口
const CACHE_TTL_ERROR_SECS: u64 = 15;
/// 进程内缓存最大容量，超出时淘汰最久未刷新的条目
const MAX_CACHE_ENTRIES: usize = 64;

/// 余额查询结果状态（前端据此决定展示余额、静默隐藏或呈现错误重试态）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum BalanceQueryStatus {
    /// 查询成功，已拿到有效余额读数
    Ok,
    /// 当前平台或当前端点（如中转代理、订阅套餐端点）未提供官方 API Key 余额接口
    Unsupported,
    /// 全局总开关或当前预设独立开关已关闭
    Disabled,
    /// 尚未填写 API Key，暂无法发起查询
    MissingKey,
    /// API Key 无效、过期或无余额查询权限（HTTP 401 / 403）
    AuthError,
    /// 触发上游限流（HTTP 429）
    RateLimited,
    /// 网络不可达、请求超时或上游返回非预期 HTTP 错误
    NetworkError,
    /// 上游返回内容格式与预期不符，无法解析余额
    ParseError,
}

/// 余额明细项分类（对应前端多语言展示标签）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum BalanceItemKind {
    /// 现金 / 充值余额
    Cash,
    /// 平台赠送余额
    Granted,
    /// 代金券余额
    Voucher,
    /// 冻结金额
    Frozen,
    /// 可用授信额度
    CreditAvailable,
}

/// 单条余额构成明细（如现金 ¥100.00、赠送 ¥10.00）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct BalanceDetailItem {
    pub kind: BalanceItemKind,
    pub amount: f64,
    pub currency: String,
}

/// 单个币种的余额汇总与明细（DeepSeek / 小米 MiMo 支持多币种账户数组）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct BalanceCurrencyInfo {
    /// 币种代码（如 "CNY"、"USD"）
    pub currency: String,
    /// 当前可用总余额
    pub total_available: f64,
    /// 该币种维度是否可用
    pub is_available: bool,
    /// 构成明细（现金 / 赠金 / 代金券等）
    pub items: Vec<BalanceDetailItem>,
}

/// 统一跨端余额查询快照（前后端唯一余额 DTO）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct ProviderBalanceSnapshot {
    pub status: BalanceQueryStatus,
    /// 匹配到的内置厂商预设 ID（如 "deepseek"、"moonshot"、"xiaomi"）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub provider_id: Option<String>,
    /// 匹配到的厂商中文名称（未命中时为 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub provider_name: Option<String>,
    /// 账户当前是否可用（false 通常代表余额耗尽或冻结）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub is_available: Option<bool>,
    /// 主展示币种（优先 CNY，其次首个币种）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub primary: Option<BalanceCurrencyInfo>,
    /// 完整币种余额列表
    #[serde(default)]
    pub currencies: Vec<BalanceCurrencyInfo>,
    /// 查询完成的 Unix 毫秒时间戳
    #[ts(type = "number")]
    pub fetched_at_ms: u64,
    /// 本次结果是否命中进程内短周期缓存
    pub from_cache: bool,
    /// 失败时的脱敏可读说明（仅错误态存在）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub error_message: Option<String>,
    /// 官方财务/充值页面链接（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub billing_url: Option<String>,
}

/// 解析后的官方余额目标（由 `resolve_balance_target` 产出）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBalanceTarget {
    pub provider_id: String,
    pub provider_name: String,
    pub adapter: String,
    pub endpoint_url: String,
    pub matched_host: String,
    pub billing_url: Option<String>,
}

/// 单条内存缓存记录（带写入时刻与到期时长，类似 Java 的带 TTL 本地缓存条目）
#[derive(Debug, Clone)]
struct CachedBalanceEntry {
    snapshot: ProviderBalanceSnapshot,
    stored_at: Instant,
    ttl: Duration,
}

/// 进程内余额查询内存缓存（托管在 Tauri State 中，线程安全）
#[derive(Default, Clone)]
pub struct BalanceCacheState {
    inner: Arc<Mutex<HashMap<String, CachedBalanceEntry>>>,
}

impl BalanceCacheState {
    /// 读取未过期的缓存快照；命中时自动将 `from_cache` 置为 `true`
    pub async fn get(&self, key: &str) -> Option<ProviderBalanceSnapshot> {
        let mut guard = self.inner.lock().await;
        if let Some(entry) = guard.get(key) {
            if entry.stored_at.elapsed() < entry.ttl {
                let mut snap = entry.snapshot.clone();
                snap.from_cache = true;
                return Some(snap);
            }
            guard.remove(key);
        }
        None
    }

    /// 写入新快照到内存缓存，超过容量上限时淘汰最早写入的条目
    pub async fn insert(&self, key: String, snapshot: ProviderBalanceSnapshot, ttl: Duration) {
        let mut guard = self.inner.lock().await;
        if guard.len() >= MAX_CACHE_ENTRIES && !guard.contains_key(&key) {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, v)| v.stored_at)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(
            key,
            CachedBalanceEntry {
                snapshot,
                stored_at: Instant::now(),
                ttl,
            },
        );
    }
}

/// 校验 `provider_presets.json` 中声明的适配器标识是否已在后端实现（供注册表单测守门）
pub fn is_supported_balance_adapter(adapter: &str) -> bool {
    matches!(adapter, "deepseek" | "moonshot" | "xiaomi")
}

/// 获取当前 Unix 毫秒时间戳
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 构造脱敏后的不可逆缓存键（SHA-256），确保内存哈希表中不保留明文 API Key
fn make_cache_key(adapter: &str, endpoint_url: &str, api_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(adapter.as_bytes());
    hasher.update(b"|");
    hasher.update(endpoint_url.as_bytes());
    hasher.update(b"|");
    hasher.update(api_key.trim().as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 从用户输入的 Base URL 中安全提取小写主机名（去除 scheme、userinfo、端口与路径）
pub fn extract_url_host(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_scheme = match trimmed.find("://") {
        Some(idx) => &trimmed[idx + 3..],
        None => trimmed,
    };
    let authority = without_scheme.split(['/', '?', '#']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    // 跳过可选的 userinfo@ 前缀
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    // 去除端口号（非 IPv6 场景）
    let host = if host_port.starts_with('[') {
        host_port.split(']').next().unwrap_or(host_port)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// 根据适配器与实际命中主机推导最终余额接口地址
///
/// 例如 Moonshot 同时运营中国大陆站（`api.moonshot.cn`）与国际站（`api.moonshot.ai`），
/// 两者路径同为 `/v1/users/me/balance`，需要按用户配置的域名发往对应站点。
fn resolve_endpoint_for_host(cap: &ProviderBalanceCapability, matched_host: &str) -> String {
    if cap.adapter == "moonshot" && matched_host == "api.moonshot.ai" {
        return "https://api.moonshot.ai/v1/users/me/balance".to_string();
    }
    cap.endpoint_url.clone()
}

/// 根据用户配置的 Base URL，从 `provider_presets.json` 严格匹配官方余额查询目标。
///
/// 返回 `None` 表示该 URL 不属于任何内置支持余额接口的官方按量直连域名（例如第三方中转网关、
/// 智谱/百炼/火山方舟等未开放接口的厂商，或小米 Token Plan / Kimi Coding 订阅套餐专属域名）。
pub fn resolve_balance_target(base_url: &str) -> Option<ResolvedBalanceTarget> {
    let host = extract_url_host(base_url)?;
    let presets = load_provider_presets();
    for preset in presets {
        let Some(cap) = preset.balance_capability else {
            continue;
        };
        if !is_supported_balance_adapter(&cap.adapter) {
            continue;
        }
        let matched = cap
            .allowed_hosts
            .iter()
            .any(|allowed| allowed.trim().eq_ignore_ascii_case(&host));
        if matched {
            let endpoint_url = resolve_endpoint_for_host(&cap, &host);
            return Some(ResolvedBalanceTarget {
                provider_id: preset.id,
                provider_name: preset.name,
                adapter: cap.adapter,
                endpoint_url,
                matched_host: host,
                billing_url: cap.billing_url,
            });
        }
    }
    None
}

/// 构造无数据状态快照（Disabled / Unsupported / MissingKey / 错误态统一工厂）
pub fn build_status_snapshot(
    status: BalanceQueryStatus,
    target: Option<&ResolvedBalanceTarget>,
    error_message: Option<String>,
) -> ProviderBalanceSnapshot {
    ProviderBalanceSnapshot {
        status,
        provider_id: target.map(|t| t.provider_id.clone()),
        provider_name: target.map(|t| t.provider_name.clone()),
        is_available: None,
        primary: None,
        currencies: Vec::new(),
        fetched_at_ms: now_millis(),
        from_cache: false,
        error_message,
        billing_url: target.and_then(|t| t.billing_url.clone()),
    }
}

/// 宽松解析 JSON 金额字段：同时兼容字符串（如 `"100.50"`）与数字（如 `100.5`）
fn parse_json_amount(value: Option<&serde_json::Value>) -> Option<f64> {
    let val = value?;
    if let Some(n) = val.as_f64() {
        return n.is_finite().then_some(n);
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        return trimmed.parse::<f64>().ok().filter(|n| n.is_finite());
    }
    None
}

/// 选取主展示币种：优先人民币（CNY），其次首个可用币种，最后回退数组首项
fn pick_primary_currency(currencies: &[BalanceCurrencyInfo]) -> Option<BalanceCurrencyInfo> {
    if currencies.is_empty() {
        return None;
    }
    currencies
        .iter()
        .find(|c| c.currency.eq_ignore_ascii_case("CNY"))
        .or_else(|| currencies.iter().find(|c| c.is_available))
        .or_else(|| currencies.first())
        .cloned()
}

/// 解析 DeepSeek 官方余额响应（`GET https://api.deepseek.com/user/balance`）
///
/// 官方示例结构：
/// ```json
/// {
///   "is_available": true,
///   "balance_infos": [
///     {
///       "currency": "CNY",
///       "total_balance": "110.00",
///       "granted_balance": "10.00",
///       "topped_up_balance": "100.00"
///     }
///   ]
/// }
/// ```
pub fn parse_deepseek_balance(
    body: &str,
    target: &ResolvedBalanceTarget,
) -> Result<ProviderBalanceSnapshot, String> {
    let root: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("响应不是合法 JSON: {}", e))?;
    let is_available = root
        .get("is_available")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| "缺少 is_available 字段".to_string())?;
    let infos = root
        .get("balance_infos")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "缺少 balance_infos 数组".to_string())?;

    let mut currencies = Vec::with_capacity(infos.len());
    for info in infos {
        let currency = info
            .get("currency")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "CNY".to_string());
        let total = parse_json_amount(info.get("total_balance"))
            .ok_or_else(|| "缺少有效的 total_balance 数值".to_string())?;

        let mut items = Vec::new();
        if let Some(cash) = parse_json_amount(info.get("topped_up_balance")) {
            items.push(BalanceDetailItem {
                kind: BalanceItemKind::Cash,
                amount: cash,
                currency: currency.clone(),
            });
        }
        if let Some(granted) = parse_json_amount(info.get("granted_balance")) {
            items.push(BalanceDetailItem {
                kind: BalanceItemKind::Granted,
                amount: granted,
                currency: currency.clone(),
            });
        }

        currencies.push(BalanceCurrencyInfo {
            currency,
            total_available: total,
            is_available: is_available && total > 0.0,
            items,
        });
    }

    if currencies.is_empty() {
        return Err("balance_infos 为空，未返回任何币种余额".to_string());
    }

    let primary = pick_primary_currency(&currencies);
    Ok(ProviderBalanceSnapshot {
        status: BalanceQueryStatus::Ok,
        provider_id: Some(target.provider_id.clone()),
        provider_name: Some(target.provider_name.clone()),
        is_available: Some(is_available),
        primary,
        currencies,
        fetched_at_ms: now_millis(),
        from_cache: false,
        error_message: None,
        billing_url: target.billing_url.clone(),
    })
}

/// 解析 Kimi / Moonshot 官方余额响应（`GET /v1/users/me/balance`）
///
/// 官方示例结构：
/// ```json
/// {
///   "code": 0,
///   "data": {
///     "available_balance": 49.58894,
///     "voucher_balance": 46.58893,
///     "cash_balance": 3.00001
///   },
///   "scode": "0x0",
///   "status": true
/// }
/// ```
pub fn parse_moonshot_balance(
    body: &str,
    target: &ResolvedBalanceTarget,
) -> Result<ProviderBalanceSnapshot, String> {
    let root: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("响应不是合法 JSON: {}", e))?;

    if root.get("status").and_then(|v| v.as_bool()) == Some(false) {
        let msg = root
            .get("message")
            .or_else(|| root.get("error").and_then(|e| e.get("message")))
            .and_then(|v| v.as_str())
            .unwrap_or("接口返回 status=false");
        return Err(msg.to_string());
    }

    let data = root
        .get("data")
        .ok_or_else(|| "缺少 data 对象".to_string())?;
    let available = parse_json_amount(data.get("available_balance"))
        .ok_or_else(|| "缺少有效的 available_balance 数值".to_string())?;

    // 国内站 api.moonshot.cn 结算币种为 CNY，国际站 api.moonshot.ai 为 USD
    let currency = if target.matched_host.eq_ignore_ascii_case("api.moonshot.ai") {
        "USD".to_string()
    } else {
        "CNY".to_string()
    };

    let mut items = Vec::new();
    if let Some(cash) = parse_json_amount(data.get("cash_balance")) {
        items.push(BalanceDetailItem {
            kind: BalanceItemKind::Cash,
            amount: cash,
            currency: currency.clone(),
        });
    }
    if let Some(voucher) = parse_json_amount(data.get("voucher_balance")) {
        items.push(BalanceDetailItem {
            kind: BalanceItemKind::Voucher,
            amount: voucher,
            currency: currency.clone(),
        });
    }

    let is_available = available > 0.0;
    let info = BalanceCurrencyInfo {
        currency,
        total_available: available,
        is_available,
        items,
    };

    Ok(ProviderBalanceSnapshot {
        status: BalanceQueryStatus::Ok,
        provider_id: Some(target.provider_id.clone()),
        provider_name: Some(target.provider_name.clone()),
        is_available: Some(is_available),
        primary: Some(info.clone()),
        currencies: vec![info],
        fetched_at_ms: now_millis(),
        from_cache: false,
        error_message: None,
        billing_url: target.billing_url.clone(),
    })
}

/// 解析小米 MiMo 官方余额响应（`GET https://api.xiaomimimo.com/v1/platform/balance`）
///
/// 官方示例结构：
/// ```json
/// {
///   "object": "balance",
///   "is_available": true,
///   "balance_infos": [
///     {
///       "currency": "CNY",
///       "cash_balance": "100.50",
///       "gift_balance": "20.00",
///       "frozen_balance": "0.00",
///       "credit_limit": "500.00",
///       "credit_available": "380.00",
///       "total_available": "500.50"
///     }
///   ]
/// }
/// ```
pub fn parse_xiaomi_balance(
    body: &str,
    target: &ResolvedBalanceTarget,
) -> Result<ProviderBalanceSnapshot, String> {
    let root: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("响应不是合法 JSON: {}", e))?;
    let is_available = root
        .get("is_available")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| "缺少 is_available 字段".to_string())?;
    let infos = root
        .get("balance_infos")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "缺少 balance_infos 数组".to_string())?;

    let mut currencies = Vec::with_capacity(infos.len());
    for info in infos {
        let currency = info
            .get("currency")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "CNY".to_string());
        let total = parse_json_amount(info.get("total_available"))
            .or_else(|| parse_json_amount(info.get("total_balance")))
            .ok_or_else(|| "缺少有效的 total_available 数值".to_string())?;

        let mut items = Vec::new();
        if let Some(cash) = parse_json_amount(info.get("cash_balance")) {
            items.push(BalanceDetailItem {
                kind: BalanceItemKind::Cash,
                amount: cash,
                currency: currency.clone(),
            });
        }
        if let Some(gift) = parse_json_amount(info.get("gift_balance")) {
            items.push(BalanceDetailItem {
                kind: BalanceItemKind::Granted,
                amount: gift,
                currency: currency.clone(),
            });
        }
        // 可用授信与冻结金额仅在非零时纳入明细，避免平时展示过多 0.00 噪音行
        if let Some(credit) = parse_json_amount(info.get("credit_available")) {
            if credit.abs() > f64::EPSILON {
                items.push(BalanceDetailItem {
                    kind: BalanceItemKind::CreditAvailable,
                    amount: credit,
                    currency: currency.clone(),
                });
            }
        }
        if let Some(frozen) = parse_json_amount(info.get("frozen_balance")) {
            if frozen.abs() > f64::EPSILON {
                items.push(BalanceDetailItem {
                    kind: BalanceItemKind::Frozen,
                    amount: frozen,
                    currency: currency.clone(),
                });
            }
        }

        currencies.push(BalanceCurrencyInfo {
            currency,
            total_available: total,
            is_available: is_available && total > 0.0,
            items,
        });
    }

    if currencies.is_empty() {
        return Err("balance_infos 为空，未返回任何币种余额".to_string());
    }

    let primary = pick_primary_currency(&currencies);
    Ok(ProviderBalanceSnapshot {
        status: BalanceQueryStatus::Ok,
        provider_id: Some(target.provider_id.clone()),
        provider_name: Some(target.provider_name.clone()),
        is_available: Some(is_available),
        primary,
        currencies,
        fetched_at_ms: now_millis(),
        from_cache: false,
        error_message: None,
        billing_url: target.billing_url.clone(),
    })
}

/// 按适配器标识分发解析响应正文
fn parse_balance_response(
    body: &str,
    target: &ResolvedBalanceTarget,
) -> Result<ProviderBalanceSnapshot, String> {
    match target.adapter.as_str() {
        "deepseek" => parse_deepseek_balance(body, target),
        "moonshot" => parse_moonshot_balance(body, target),
        "xiaomi" => parse_xiaomi_balance(body, target),
        other => Err(format!("未实现的余额适配器: {}", other)),
    }
}

/// 从上游 HTTP 错误响应体中提取简短脱敏说明（绝不原样吐出可能含凭证的大段原文）
fn extract_upstream_error_brief(body: &str, api_key: &str) -> String {
    let raw = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|val| {
            val.get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .or_else(|| val.get("message"))
                .or_else(|| val.get("msg"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_else(|| body.trim().to_string());

    let trimmed_key = api_key.trim();
    let sanitized = if !trimmed_key.is_empty() {
        raw.replace(trimmed_key, "***")
    } else {
        raw
    };

    let compact: String = sanitized
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect();
    compact
}

/// 统一余额查询入口（带域名白名单校验、短周期内存缓存、10 秒超时与脱敏错误分类）
pub async fn query_balance_by_credentials(
    base_url: &str,
    api_key: &str,
    force_refresh: bool,
    cache: &BalanceCacheState,
) -> ProviderBalanceSnapshot {
    let Some(target) = resolve_balance_target(base_url) else {
        return build_status_snapshot(BalanceQueryStatus::Unsupported, None, None);
    };

    let trimmed_key = api_key.trim();
    if trimmed_key.is_empty() {
        return build_status_snapshot(BalanceQueryStatus::MissingKey, Some(&target), None);
    }

    let cache_key = make_cache_key(&target.adapter, &target.endpoint_url, trimmed_key);
    if !force_refresh {
        if let Some(cached) = cache.get(&cache_key).await {
            return cached;
        }
    }

    let client = build_utility_client();
    let req = client
        .get(&target.endpoint_url)
        .header("Authorization", format!("Bearer {}", trimmed_key))
        .header("Accept", "application/json");

    let label = format!("{} 余额查询", target.provider_name);
    let snapshot =
        match send_non_stream_and_read_with_timeout(req, &label, BALANCE_HTTP_TIMEOUT_SECS).await {
            Ok((status_code, body)) if (200..300).contains(&status_code) => {
                match parse_balance_response(&body, &target) {
                    Ok(ok_snap) => ok_snap,
                    Err(parse_err) => build_status_snapshot(
                        BalanceQueryStatus::ParseError,
                        Some(&target),
                        Some(parse_err),
                    ),
                }
            }
            Ok((status_code, body)) if status_code == 401 || status_code == 403 => {
                let brief = extract_upstream_error_brief(&body, trimmed_key);
                let msg = if brief.is_empty() {
                    format!("鉴权失败（HTTP {}），请检查 API Key 是否有效", status_code)
                } else {
                    format!("鉴权失败（HTTP {}）：{}", status_code, brief)
                };
                build_status_snapshot(BalanceQueryStatus::AuthError, Some(&target), Some(msg))
            }
            Ok((429, _)) => build_status_snapshot(
                BalanceQueryStatus::RateLimited,
                Some(&target),
                Some("请求过于频繁（HTTP 429），请稍后再试".to_string()),
            ),
            Ok((status_code, body)) => {
                let brief = extract_upstream_error_brief(&body, trimmed_key);
                let msg = if brief.is_empty() {
                    format!("上游返回 HTTP {}", status_code)
                } else {
                    format!("HTTP {}：{}", status_code, brief)
                };
                build_status_snapshot(BalanceQueryStatus::NetworkError, Some(&target), Some(msg))
            }
            Err(api_err) => {
                let safe_msg = api_err.to_string().replace(trimmed_key, "***");
                build_status_snapshot(
                    BalanceQueryStatus::NetworkError,
                    Some(&target),
                    Some(safe_msg),
                )
            }
        };

    let ttl = if snapshot.status == BalanceQueryStatus::Ok {
        Duration::from_secs(CACHE_TTL_OK_SECS)
    } else {
        Duration::from_secs(CACHE_TTL_ERROR_SECS)
    };
    cache.insert(cache_key, snapshot.clone(), ttl).await;
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_url_host_handles_variants_safely() {
        assert_eq!(
            extract_url_host("https://api.deepseek.com"),
            Some("api.deepseek.com".to_string())
        );
        assert_eq!(
            extract_url_host("https://API.MOONSHOT.CN/v1/chat/completions?foo=1"),
            Some("api.moonshot.cn".to_string())
        );
        assert_eq!(
            extract_url_host("https://api.xiaomimimo.com:443/anthropic/"),
            Some("api.xiaomimimo.com".to_string())
        );
        assert_eq!(extract_url_host("   "), None);
    }

    #[test]
    fn resolve_balance_target_matches_official_and_blocks_proxy_or_plan_hosts() {
        // 官方 OpenAI 与 Anthropic 端点均应命中对应余额适配器
        let ds_openai =
            resolve_balance_target("https://api.deepseek.com").expect("应命中 DeepSeek");
        assert_eq!(ds_openai.adapter, "deepseek");
        assert_eq!(
            ds_openai.endpoint_url,
            "https://api.deepseek.com/user/balance"
        );

        let ds_anthropic = resolve_balance_target("https://api.deepseek.com/anthropic")
            .expect("Anthropic 端点同样复用官方 Key");
        assert_eq!(ds_anthropic.adapter, "deepseek");

        let kimi_cn =
            resolve_balance_target("https://api.moonshot.cn/v1").expect("应命中 Kimi 国内站");
        assert_eq!(
            kimi_cn.endpoint_url,
            "https://api.moonshot.cn/v1/users/me/balance"
        );

        let kimi_ai =
            resolve_balance_target("https://api.moonshot.ai/v1").expect("应命中 Kimi 国际站");
        assert_eq!(
            kimi_ai.endpoint_url,
            "https://api.moonshot.ai/v1/users/me/balance"
        );

        let mimo = resolve_balance_target("https://api.xiaomimimo.com/anthropic")
            .expect("应命中小米 MiMo");
        assert_eq!(
            mimo.endpoint_url,
            "https://api.xiaomimimo.com/v1/platform/balance"
        );

        // 订阅套餐专属域名、未开放接口的官方平台、第三方中转代理必须返回 None（不得误打官方余额接口）
        assert!(resolve_balance_target("https://token-plan-cn.xiaomimimo.com/anthropic").is_none());
        assert!(resolve_balance_target("https://api.kimi.com/coding").is_none());
        assert!(resolve_balance_target("https://open.bigmodel.cn/api/paas/v4").is_none());
        assert!(
            resolve_balance_target("https://dashscope.aliyuncs.com/compatible-mode/v1").is_none()
        );
        assert!(resolve_balance_target("https://proxy.my-company.com/v1").is_none());
    }

    #[test]
    fn parse_deepseek_balance_prefers_cny_and_extracts_breakdown() {
        let target = resolve_balance_target("https://api.deepseek.com").unwrap();
        let body = r#"{
            "is_available": true,
            "balance_infos": [
                {
                    "currency": "USD",
                    "total_balance": "12.50",
                    "granted_balance": "2.50",
                    "topped_up_balance": "10.00"
                },
                {
                    "currency": "CNY",
                    "total_balance": "110.00",
                    "granted_balance": "10.00",
                    "topped_up_balance": "100.00"
                }
            ]
        }"#;

        let snap = parse_deepseek_balance(body, &target).expect("DeepSeek 余额应解析成功");
        assert_eq!(snap.status, BalanceQueryStatus::Ok);
        assert_eq!(snap.is_available, Some(true));
        assert_eq!(snap.currencies.len(), 2);

        let primary = snap.primary.expect("应选出主币种");
        assert_eq!(primary.currency, "CNY");
        assert!((primary.total_available - 110.0).abs() < 1e-6);
        assert_eq!(primary.items.len(), 2);
        assert_eq!(primary.items[0].kind, BalanceItemKind::Cash);
        assert!((primary.items[0].amount - 100.0).abs() < 1e-6);
        assert_eq!(primary.items[1].kind, BalanceItemKind::Granted);
        assert!((primary.items[1].amount - 10.0).abs() < 1e-6);
    }

    #[test]
    fn parse_moonshot_balance_handles_cn_and_ai_currencies() {
        let target_cn = resolve_balance_target("https://api.moonshot.cn/v1").unwrap();
        let body = r#"{
            "code": 0,
            "data": {
                "available_balance": 49.58894,
                "voucher_balance": 46.58893,
                "cash_balance": 3.00001
            },
            "scode": "0x0",
            "status": true
        }"#;
        let snap_cn = parse_moonshot_balance(body, &target_cn).expect("Kimi 国内站应解析成功");
        assert_eq!(snap_cn.is_available, Some(true));
        let primary_cn = snap_cn.primary.unwrap();
        assert_eq!(primary_cn.currency, "CNY");
        assert!((primary_cn.total_available - 49.58894).abs() < 1e-6);
        assert_eq!(primary_cn.items[0].kind, BalanceItemKind::Cash);
        assert_eq!(primary_cn.items[1].kind, BalanceItemKind::Voucher);

        let target_ai = resolve_balance_target("https://api.moonshot.ai/v1").unwrap();
        let snap_ai = parse_moonshot_balance(body, &target_ai).expect("Kimi 国际站应解析成功");
        assert_eq!(snap_ai.primary.unwrap().currency, "USD");
    }

    #[test]
    fn parse_xiaomi_balance_extracts_cash_gift_credit_and_skips_zero_frozen() {
        let target = resolve_balance_target("https://api.xiaomimimo.com/v1").unwrap();
        let body = r#"{
            "object": "balance",
            "is_available": true,
            "balance_infos": [
                {
                    "currency": "CNY",
                    "cash_balance": "100.50",
                    "gift_balance": "20.00",
                    "frozen_balance": "0.00",
                    "credit_limit": "500.00",
                    "credit_available": "380.00",
                    "total_available": "500.50"
                }
            ]
        }"#;
        let snap = parse_xiaomi_balance(body, &target).expect("小米 MiMo 余额应解析成功");
        assert_eq!(snap.status, BalanceQueryStatus::Ok);
        let primary = snap.primary.unwrap();
        assert_eq!(primary.currency, "CNY");
        assert!((primary.total_available - 500.50).abs() < 1e-6);
        assert_eq!(primary.items.len(), 3);
        assert_eq!(primary.items[0].kind, BalanceItemKind::Cash);
        assert_eq!(primary.items[1].kind, BalanceItemKind::Granted);
        assert_eq!(primary.items[2].kind, BalanceItemKind::CreditAvailable);
    }

    #[tokio::test]
    async fn cache_returns_cached_snapshot_until_expired_and_never_stores_plaintext_key() {
        let cache = BalanceCacheState::default();
        let secret = "sk-super-secret-value-123456";
        let key = make_cache_key("deepseek", "https://api.deepseek.com/user/balance", secret);
        assert!(!key.contains(secret), "缓存键不得包含明文 API Key");

        let target = resolve_balance_target("https://api.deepseek.com").unwrap();
        let snap = build_status_snapshot(BalanceQueryStatus::Ok, Some(&target), None);
        cache
            .insert(key.clone(), snap, Duration::from_secs(60))
            .await;

        let hit = cache.get(&key).await.expect("有效期内应命中缓存");
        assert!(hit.from_cache);
    }

    #[test]
    fn extract_upstream_error_brief_masks_api_key() {
        let secret = "sk-secret-999";
        let body = r#"{"error":{"message":"Invalid key sk-secret-999 provided"}}"#;
        let brief = extract_upstream_error_brief(body, secret);
        assert!(!brief.contains(secret));
        assert!(brief.contains("***"));
    }
}
