//! Apply saved HTTP settings and publish live credential snapshots.
use super::*;

impl AppState {
    pub fn server_policy(&self) -> crate::server::ServerPolicy {
        let token = (!self.server_token.trim().is_empty()).then(|| self.server_token.clone());
        crate::server::ServerPolicy::from_settings(
            &self.settings,
            token,
            self.credentials,
            &self.credential_issues,
            &self.api_key,
            &self.service_secrets,
        )
    }

    pub fn refresh_server_credentials(&self) {
        if let Some(server) = &self.server {
            server.update_policy(self.server_policy());
        }
    }

    /// Save Open Service connection & security settings atomically with the keychain token
    /// and apply them to the live HTTP listener.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_open_service(
        &mut self,
        port: u16,
        lan: bool,
        auth_required: bool,
        new_token: Option<String>,
        clear_token: bool,
        allowed_origins: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.credentials == CredentialAccess::Pending
            && (auth_required || new_token.is_some() || clear_token)
        {
            return Err("正在读取访问凭据，请稍后再保存令牌设置。".into());
        }
        if new_token.as_deref().is_some_and(|value| {
            value.trim().len() > 512 || !value.trim().bytes().all(|b| b.is_ascii_graphic())
        }) {
            return Err("令牌可用 1–512 个可见的英文字母、数字或半角符号。".into());
        }
        let effective_token = if clear_token {
            String::new()
        } else if let Some(token) = new_token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            token.to_string()
        } else {
            self.server_token.clone()
        };
        if lan && self.settings.local_only {
            return Err("仅限本机处理，局域网共享已关闭。".into());
        }
        if lan && (!auth_required || effective_token.is_empty()) {
            return Err("开启局域网监听前，请先设置访问令牌。".to_string());
        }
        if auth_required && effective_token.is_empty() {
            return Err("启用访问令牌保护时，请输入或生成一个令牌。".to_string());
        }

        let mut next = self.settings.clone();
        next.server_port = port;
        next.server_lan = lan;
        next.server_auth_required = auth_required;
        next.server_allowed_origins = allowed_origins;
        let next = next.normalized();
        let policy = crate::server::ServerPolicy::from_settings(
            &next,
            (!effective_token.is_empty()).then(|| effective_token.clone()),
            self.credentials,
            &self.credential_issues,
            &self.api_key,
            &self.service_secrets,
        );

        let mut secrets = keychain::SecretChanges::default();
        if clear_token {
            secrets.remove_server_token();
        } else if let Some(token) = new_token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            secrets.set_server_token(token);
        }

        let need_rebind = next.server_enabled
            && self.server.as_ref().is_none_or(|server| {
                server.port() != next.server_port || server.lan() != next.server_lan
            });
        let same_port_rebind = need_rebind
            && self
                .server
                .as_ref()
                .is_some_and(|server| server.port() == next.server_port);

        let previous_policy = self.server_policy();
        let previous_port = self.settings.server_port;
        let replacement = if need_rebind {
            if same_port_rebind {
                self.server = None;
            }
            match crate::server::start(next.server_port, policy.clone()) {
                Ok(server) => Some(server),
                Err(error) => {
                    if same_port_rebind {
                        self.server = crate::server::start(previous_port, previous_policy).ok();
                    }
                    return Err(error);
                }
            }
        } else {
            None
        };

        if let Err(error) = secrets.save_change(&self.store, &self.settings, &next) {
            if same_port_rebind {
                drop(replacement);
                self.server = crate::server::start(previous_port, previous_policy).ok();
            }
            return Err(format!("开放服务保存失败：{error}"));
        }

        self.settings = next;
        self.server_token = effective_token;
        self.credential_issues.token = None;
        self.update_credential_access();
        if let Some(server) = replacement {
            self.server = Some(server);
            self.server_error = None;
            self.server_retry_at = None;
        } else if let Some(server) = &self.server {
            server.update_policy(policy);
            self.server_error = None;
        }
        cx.notify();
        Ok(())
    }

    /// Start, stop or move the local interface to match the current settings.
    pub fn reconcile_server(&mut self, cx: &mut Context<Self>) {
        if !self.settings.server_enabled {
            self.server = None;
            self.server_error = None;
            self.server_retry_at = None;
            return;
        }
        let policy = self.server_policy();
        let desired_port = self.settings.server_port;
        let desired_lan = self.settings.server_lan && !self.settings.local_only;
        if let Some(server) = &self.server
            && server.port() == desired_port
            && server.lan() == desired_lan
        {
            server.update_policy(policy);
            self.server_error = None;
            return;
        }
        self.server = None;
        match crate::server::start(desired_port, policy) {
            Ok(server) => {
                self.server = Some(server);
                self.server_error = None;
                self.server_retry_at = None;
            }
            Err(message) => {
                self.server_error = Some(message.clone());
                self.server_retry_at = Some(Instant::now());
                self.set_toast(format!("开放服务没有启动：{message}"), cx);
            }
        }
    }

    /// How often to try the local interface again after a failed start.
    const SERVER_RETRY_INTERVAL: Duration = Duration::from_secs(30);

    /// Try to bind the local interface again after it failed at launch. The port is often
    /// held by another program that goes away later; without this the API stayed dead
    /// until the next restart. Silent on purpose — the settings page already says so.
    pub fn retry_server(&mut self, cx: &mut Context<Self>) {
        if self.server.is_some() || !self.settings.server_enabled {
            return;
        }
        let Some(last) = self.server_retry_at else {
            return;
        };
        if last.elapsed() < Self::SERVER_RETRY_INTERVAL {
            return;
        }
        self.server_retry_at = Some(Instant::now());
        if let Ok(server) = crate::server::start(self.settings.server_port, self.server_policy()) {
            self.server = Some(server);
            self.server_error = None;
            self.server_retry_at = None;
            cx.notify();
        }
    }
}
