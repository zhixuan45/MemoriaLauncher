//! LittleSkin OAuth 2.0 设备代码授权流 (Device Authorization Grant - RFC 8628)
//!
//! 参考文档: <https://manual.littlesk.in/advanced/oauth2/device-authorization-grant>
//! 流程包含两阶段：
//! 1. 请求设备代码对：向 `/oauth/device_code` 请求设备码与用户码；
//! 2. 轮询令牌：向 `/oauth/token` 轮询授权状态，处理 pending、slow_down、expired_token、access_denied 与最终令牌置换。

use crate::{
    runtime::auth::{DeviceCodeStart, DevicePollResult},
    LauncherError, LauncherResult,
};
use std::collections::HashMap;

/// LittleSkin 设备代码申请默认端点
pub const LITTLESKIN_DEVICE_CODE_ENDPOINT: &str = "https://open.littleskin.cn/oauth/device_code";

/// LittleSkin 令牌发放与轮询端点
pub const LITTLESKIN_TOKEN_ENDPOINT: &str = "https://open.littleskin.cn/oauth/token";

/// LittleSkin 用户验证页面基础地址
pub const LITTLESKIN_DEFAULT_LINK_URI: &str = "https://open.littleskin.cn/oauth/link";

/// 面向 Minecraft 启动器外置登录建议的 scope：请求角色选择支持
pub const LITTLESKIN_DEFAULT_LAUNCHER_SCOPE: &str = "openid Yggdrasil.PlayerProfiles.Select";

/// 普通只读用户资料权限
pub const LITTLESKIN_DEFAULT_USER_READ_SCOPE: &str = "User.Read";

/// LittleSkin OAuth 客户端配置
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LittleSkinAuthConfig {
    pub client_id: String,
    pub scope: Option<String>,
    device_code_endpoint: Option<String>,
    token_endpoint: Option<String>,
}

impl LittleSkinAuthConfig {
    /// 构造基础 LittleSkin 客户端配置（未显式指定 scope 时由服务端采用默认权限）
    pub fn new(client_id: impl Into<String>) -> LauncherResult<Self> {
        let client_id = client_id.into();
        if client_id.trim().is_empty() {
            return Err(LauncherError::AuthUnavailable(
                "LittleSkin 认证缺少 client_id".into(),
            ));
        }
        Ok(Self {
            client_id: client_id.trim().to_string(),
            scope: None,
            device_code_endpoint: None,
            token_endpoint: None,
        })
    }

    /// 构造面向启动器外置登录的推荐配置（预置 `openid Yggdrasil.PlayerProfiles.Select` 作用域）
    pub fn default_for_launcher(client_id: impl Into<String>) -> LauncherResult<Self> {
        let mut config = Self::new(client_id)?;
        config.scope = Some(LITTLESKIN_DEFAULT_LAUNCHER_SCOPE.to_string());
        Ok(config)
    }

    /// 设置请求的授权范围
    pub fn with_scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// 覆盖设备码申请与令牌轮询端点（主要用于测试与私有端点模拟）
    pub fn with_custom_endpoints(
        mut self,
        device_code_endpoint: impl Into<String>,
        token_endpoint: impl Into<String>,
    ) -> Self {
        self.device_code_endpoint = Some(device_code_endpoint.into());
        self.token_endpoint = Some(token_endpoint.into());
        self
    }

    pub fn device_code_endpoint(&self) -> &str {
        self.device_code_endpoint
            .as_deref()
            .unwrap_or(LITTLESKIN_DEVICE_CODE_ENDPOINT)
    }

    pub fn token_endpoint(&self) -> &str {
        self.token_endpoint
            .as_deref()
            .unwrap_or(LITTLESKIN_TOKEN_ENDPOINT)
    }
}

/// LittleSkin 令牌响应结果
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LittleSkinTokenResponse {
    pub token_type: String,
    pub access_token: String,
    pub expires_in: u64,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
}

/// LittleSkin 设备代码轮询状态
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LittleSkinPollResult {
    /// 用户尚未在网页完成授权
    Pending,
    /// 客户端轮询过于频繁，应增加轮询等待间隔 (至少 +5s)
    SlowDown,
    /// 授权完成并获得访问令牌
    Success(LittleSkinTokenResponse),
}

impl From<LittleSkinTokenResponse> for DevicePollResult {
    fn from(resp: LittleSkinTokenResponse) -> Self {
        DevicePollResult::Success {
            access_token: resp.access_token,
            refresh_token: resp.refresh_token.unwrap_or_default(),
        }
    }
}

/// LittleSkin 认证客户端
#[derive(Clone)]
pub struct LittleSkinAuthClient {
    config: LittleSkinAuthConfig,
    http_client: reqwest::Client,
}

impl LittleSkinAuthClient {
    pub fn new(config: LittleSkinAuthConfig) -> LauncherResult<Self> {
        let http_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| LauncherError::AuthUnavailable(format!("初始化 HTTP 客户端失败: {e}")))?;
        Ok(Self { config, http_client })
    }

    pub fn config(&self) -> &LittleSkinAuthConfig {
        &self.config
    }

    /// 发起设备代码授权请求
    pub async fn begin_device_login(&self) -> LauncherResult<DeviceCodeStart> {
        self.request_device_code().await
    }

    /// 发起设备代码授权请求（获取设备码对）
    pub async fn request_device_code(&self) -> LauncherResult<DeviceCodeStart> {
        let mut form = HashMap::new();
        form.insert("client_id", self.config.client_id.as_str());
        if let Some(scope) = &self.config.scope {
            form.insert("scope", scope.as_str());
        }

        let response = self
            .http_client
            .post(self.config.device_code_endpoint())
            .header(reqwest::header::ACCEPT, "application/json")
            .form(&form)
            .send()
            .await
            .map_err(|e| LauncherError::AuthUnavailable(format!("请求 LittleSkin 设备代码失败: {e}")))?;

        let status = response.status();
        let req_id = response
            .headers()
            .get("X-Yggdralt-Req-ID")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let desc = parse_error_description(&body);
            let req_id_suffix = req_id.map(|id| format!(" [Req ID: {id}]")).unwrap_or_default();
            return Err(LauncherError::AuthUnavailable(format!(
                "获取 LittleSkin 设备代码失败 ({status}): {desc}{req_id_suffix}"
            )));
        }

        let mut start: DeviceCodeStart = response
            .json()
            .await
            .map_err(|e| LauncherError::AuthUnavailable(format!("解析 LittleSkin 设备代码响应失败: {e}")))?;

        if start.message.is_none() {
            start.message = Some(format!(
                "请在浏览器中打开 {} 并输入设备代码 {}",
                start.verification_uri, start.user_code
            ));
        }

        Ok(start)
    }

    /// 轮询设备代码授权状态
    pub async fn poll_device_token(&self, device_code: &str) -> LauncherResult<LittleSkinPollResult> {
        let trimmed_code = device_code.trim();
        if trimmed_code.is_empty() {
            return Err(LauncherError::AuthUnavailable("设备代码不能为空".into()));
        }

        let form = [
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("client_id", self.config.client_id.as_str()),
            ("device_code", trimmed_code),
        ];

        let response = self
            .http_client
            .post(self.config.token_endpoint())
            .header(reqwest::header::ACCEPT, "application/json")
            .form(&form)
            .send()
            .await
            .map_err(|e| LauncherError::AuthUnavailable(format!("轮询 LittleSkin 设备令牌失败: {e}")))?;

        let status = response.status();
        let req_id = response
            .headers()
            .get("X-Yggdralt-Req-ID")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        let body = response
            .text()
            .await
            .map_err(|e| LauncherError::AuthUnavailable(format!("读取 LittleSkin 令牌响应失败: {e}")))?;

        if status.is_success() {
            let token_resp: LittleSkinTokenResponse = serde_json::from_str(&body)
                .map_err(|e| LauncherError::AuthUnavailable(format!("解析 LittleSkin 令牌响应失败: {e}")))?;
            return Ok(LittleSkinPollResult::Success(token_resp));
        }

        let req_id_suffix = req_id.map(|id| format!(" [Req ID: {id}]")).unwrap_or_default();

        if status == reqwest::StatusCode::BAD_REQUEST {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                if let Some(error) = value.get("error").and_then(|v| v.as_str()) {
                    return match error {
                        "authorization_pending" => Ok(LittleSkinPollResult::Pending),
                        "slow_down" => Ok(LittleSkinPollResult::SlowDown),
                        "expired_token" => Err(LauncherError::AuthUnavailable(format!(
                            "设备代码已过期，请重新发起登录{req_id_suffix}"
                        ))),
                        "access_denied" => {
                            let desc = value
                                .get("error_description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("用户拒绝了授权申请");
                            Err(LauncherError::AuthUnavailable(format!(
                                "LittleSkin 授权已被拒绝: {desc}{req_id_suffix}"
                            )))
                        }
                        other => {
                            let desc = value
                                .get("error_description")
                                .and_then(|v| v.as_str())
                                .unwrap_or(other);
                            Err(LauncherError::AuthUnavailable(format!(
                                "LittleSkin 设备认证失败: {desc}{req_id_suffix}"
                            )))
                        }
                    };
                }
            }
        }

        let desc = parse_error_description(&body);
        Err(LauncherError::AuthUnavailable(format!(
            "轮询 LittleSkin 设备授权失败 ({status}): {desc}{req_id_suffix}"
        )))
    }
}

fn parse_error_description(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(desc) = v.get("error_description").and_then(|d| d.as_str()) {
            return desc.to_string();
        }
        if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
            return err.to_string();
        }
        if let Some(msg) = v.get("message").and_then(|m| m.as_str()) {
            return msg.to_string();
        }
    }
    if body.trim().is_empty() {
        "未知错误".to_string()
    } else {
        body.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_validation_and_defaults() {
        assert!(LittleSkinAuthConfig::new("").is_err());
        assert!(LittleSkinAuthConfig::new("   ").is_err());

        let cfg = LittleSkinAuthConfig::new("test_client").unwrap();
        assert_eq!(cfg.client_id, "test_client");
        assert_eq!(cfg.device_code_endpoint(), LITTLESKIN_DEVICE_CODE_ENDPOINT);
        assert_eq!(cfg.token_endpoint(), LITTLESKIN_TOKEN_ENDPOINT);
        assert!(cfg.scope.is_none());

        let launcher_cfg = LittleSkinAuthConfig::default_for_launcher("launcher_id").unwrap();
        assert_eq!(launcher_cfg.client_id, "launcher_id");
        assert_eq!(
            launcher_cfg.scope.as_deref(),
            Some(LITTLESKIN_DEFAULT_LAUNCHER_SCOPE)
        );

        let custom = cfg
            .with_scope("custom_scope")
            .with_custom_endpoints("http://localhost/code", "http://localhost/token");
        assert_eq!(custom.scope.as_deref(), Some("custom_scope"));
        assert_eq!(custom.device_code_endpoint(), "http://localhost/code");
        assert_eq!(custom.token_endpoint(), "http://localhost/token");
    }

    async fn spawn_mock_oauth_server(
        status: u16,
        body: &'static str,
        custom_header: Option<(&'static str, &'static str)>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        crate::initialize_runtime();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{}", addr);
        let handle = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let status_line = match status {
                    200 => "HTTP/1.1 200 OK",
                    400 => "HTTP/1.1 400 Bad Request",
                    500 => "HTTP/1.1 500 Internal Server Error",
                    _ => "HTTP/1.1 404 Not Found",
                };
                let extra_header = match custom_header {
                    Some((k, v)) => format!("{k}: {v}\r\n"),
                    None => String::new(),
                };
                let response = format!(
                    "{status_line}\r\n{extra_header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        (url, handle)
    }

    #[tokio::test]
    async fn request_device_code_success_with_complete_uri() {
        let body = r#"{
            "user_code": "WDJB-MJHT",
            "device_code": "GmHB9AjMG64W5FDu1JY8Nd78ng",
            "verification_uri": "https://open.littleskin.cn/oauth/link",
            "verification_uri_complete": "https://open.littleskin.cn/oauth/link?user_code=WDJB-MJHT",
            "expires_in": 300,
            "interval": 5
        }"#;
        let (url, _h) = spawn_mock_oauth_server(200, body, Some(("X-Yggdralt-Req-ID", "req-12345"))).await;
        let config = LittleSkinAuthConfig::default_for_launcher("ls_client")
            .unwrap()
            .with_custom_endpoints(&url, &url);
        let client = LittleSkinAuthClient::new(config).unwrap();
        let start = client.request_device_code().await.unwrap();

        assert_eq!(start.user_code, "WDJB-MJHT");
        assert_eq!(start.device_code, "GmHB9AjMG64W5FDu1JY8Nd78ng");
        assert_eq!(start.verification_uri, "https://open.littleskin.cn/oauth/link");
        assert_eq!(
            start.verification_uri_complete.as_deref(),
            Some("https://open.littleskin.cn/oauth/link?user_code=WDJB-MJHT")
        );
        assert_eq!(start.expires_in, 300);
        assert_eq!(start.interval, 5);
        assert!(start.message.unwrap().contains("WDJB-MJHT"));
    }

    #[tokio::test]
    async fn request_device_code_error_extracts_description_and_req_id() {
        let body = r#"{"error":"invalid_client","error_description":"Client authentication failed"}"#;
        let (url, _h) = spawn_mock_oauth_server(400, body, Some(("X-Yggdralt-Req-ID", "req-err-99"))).await;
        let config = LittleSkinAuthConfig::new("invalid_client")
            .unwrap()
            .with_custom_endpoints(&url, &url);
        let client = LittleSkinAuthClient::new(config).unwrap();
        let err = client.request_device_code().await.unwrap_err();

        match err {
            LauncherError::AuthUnavailable(msg) => {
                assert!(msg.contains("Client authentication failed"));
                assert!(msg.contains("req-err-99"));
            }
            other => panic!("预期 AuthUnavailable，实际得到: {:?}", other),
        }
    }

    #[tokio::test]
    async fn poll_device_token_pending_and_slow_down() {
        let (url_pending, _h1) = spawn_mock_oauth_server(400, r#"{"error":"authorization_pending"}"#, None).await;
        let config = LittleSkinAuthConfig::new("ls_client")
            .unwrap()
            .with_custom_endpoints(&url_pending, &url_pending);
        let client = LittleSkinAuthClient::new(config).unwrap();
        let res = client.poll_device_token("dev_code").await.unwrap();
        assert_eq!(res, LittleSkinPollResult::Pending);

        let (url_slow, _h2) = spawn_mock_oauth_server(400, r#"{"error":"slow_down"}"#, None).await;
        let config = LittleSkinAuthConfig::new("ls_client")
            .unwrap()
            .with_custom_endpoints(&url_slow, &url_slow);
        let client = LittleSkinAuthClient::new(config).unwrap();
        let res = client.poll_device_token("dev_code").await.unwrap();
        assert_eq!(res, LittleSkinPollResult::SlowDown);
    }

    #[tokio::test]
    async fn poll_device_token_expired_and_denied() {
        let (url_exp, _h1) = spawn_mock_oauth_server(
            400,
            r#"{"error":"expired_token"}"#,
            Some(("X-Yggdralt-Req-ID", "req-exp-1")),
        ).await;
        let config = LittleSkinAuthConfig::new("ls_client")
            .unwrap()
            .with_custom_endpoints(&url_exp, &url_exp);
        let client = LittleSkinAuthClient::new(config).unwrap();
        let err = client.poll_device_token("dev_code").await.unwrap_err();
        match err {
            LauncherError::AuthUnavailable(msg) => {
                assert!(msg.contains("设备代码已过期"));
                assert!(msg.contains("req-exp-1"));
            }
            other => panic!("预期 AuthUnavailable，实际得到: {:?}", other),
        }

        let (url_denied, _h2) = spawn_mock_oauth_server(
            400,
            r#"{"error":"access_denied","error_description":"User canceled"}"#,
            Some(("X-Yggdralt-Req-ID", "req-denied-2")),
        ).await;
        let config = LittleSkinAuthConfig::new("ls_client")
            .unwrap()
            .with_custom_endpoints(&url_denied, &url_denied);
        let client = LittleSkinAuthClient::new(config).unwrap();
        let err = client.poll_device_token("dev_code").await.unwrap_err();
        match err {
            LauncherError::AuthUnavailable(msg) => {
                assert!(msg.contains("User canceled"));
                assert!(msg.contains("req-denied-2"));
            }
            other => panic!("预期 AuthUnavailable，实际得到: {:?}", other),
        }
    }

    #[tokio::test]
    async fn poll_device_token_success_parses_tokens() {
        let body = r#"{
            "token_type": "Bearer",
            "expires_in": 259200,
            "access_token": "ls_access_token_sample",
            "refresh_token": "ls_refresh_token_sample",
            "id_token": "ls_id_jwt_token_sample",
            "scope": "openid Yggdrasil.PlayerProfiles.Select"
        }"#;
        let (url, _h) = spawn_mock_oauth_server(200, body, None).await;
        let config = LittleSkinAuthConfig::new("ls_client")
            .unwrap()
            .with_custom_endpoints(&url, &url);
        let client = LittleSkinAuthClient::new(config).unwrap();
        let res = client.poll_device_token("dev_code").await.unwrap();

        match res {
            LittleSkinPollResult::Success(token) => {
                assert_eq!(token.token_type, "Bearer");
                assert_eq!(token.access_token, "ls_access_token_sample");
                assert_eq!(token.refresh_token.as_deref(), Some("ls_refresh_token_sample"));
                assert_eq!(token.id_token.as_deref(), Some("ls_id_jwt_token_sample"));
                assert_eq!(token.expires_in, 259200);

                let general: DevicePollResult = token.into();
                assert_eq!(
                    general,
                    DevicePollResult::Success {
                        access_token: "ls_access_token_sample".into(),
                        refresh_token: "ls_refresh_token_sample".into(),
                    }
                );
            }
            other => panic!("预期 Success，实际得到: {:?}", other),
        }
    }

    #[tokio::test]
    async fn poll_device_token_rejects_empty_code() {
        let config = LittleSkinAuthConfig::new("ls_client").unwrap();
        let client = LittleSkinAuthClient::new(config).unwrap();
        assert!(client.poll_device_token("").await.is_err());
        assert!(client.poll_device_token("   ").await.is_err());
    }
}
