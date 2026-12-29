use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use qol_runtime::{could_not, Refusal};
use qol_sync::Mutex;
use serde::{Deserialize, Serialize};

use super::service::{has_github_access, SyncService};
use crate::features::auth::{cumulative_scopes_for, AuthProvider};
use crate::features::github_auth::{GitHubAuthService, GitHubAuthSessionState};

pub(crate) trait ProfileHost: Send + Sync {
    fn apply(&self);
    fn profile_count(&self) -> usize;
    fn switch(&self, name: &str) -> Result<()>;
    fn install_missing(&self) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + '_>>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum GitHubConnectState {
    #[default]
    Idle,
    Waiting {
        user_code: String,
        verification_uri: String,
    },
    Connecting,
    Choosing,
    Installing,
    Incomplete {
        message: String,
    },
    Failed {
        message: String,
    },
}

pub(crate) struct GitHubConnect {
    auth: Arc<GitHubAuthService>,
    sync: Arc<SyncService>,
    host: Arc<dyn ProfileHost>,
    state: Mutex<GitHubConnectState>,
}

impl GitHubConnect {
    pub(crate) fn new(
        auth: Arc<GitHubAuthService>,
        sync: Arc<SyncService>,
        host: Arc<dyn ProfileHost>,
    ) -> Self {
        Self {
            auth,
            sync,
            host,
            state: Mutex::new(GitHubConnectState::Idle),
        }
    }

    pub(crate) fn state(&self) -> GitHubConnectState {
        self.state.lock().clone()
    }

    fn set(&self, next: GitHubConnectState) {
        *self.state.lock() = next;
    }

    fn busy(&self) -> bool {
        matches!(
            self.state(),
            GitHubConnectState::Waiting { .. }
                | GitHubConnectState::Connecting
                | GitHubConnectState::Installing
        )
    }

    pub(crate) async fn start(self: &Arc<Self>) -> Result<GitHubConnectState> {
        if self.busy() {
            return Ok(self.state());
        }
        if has_github_access() {
            self.set(GitHubConnectState::Connecting);
            tokio::spawn(Arc::clone(self).bootstrap());
            return Ok(self.state());
        }
        let started = self
            .auth
            .start(&cumulative_scopes_for(AuthProvider::GitHub))
            .await?;
        self.set(GitHubConnectState::Waiting {
            user_code: started.user_code,
            verification_uri: started.verification_uri,
        });
        let interval = Duration::from_secs(started.interval.max(1));
        tokio::spawn(Arc::clone(self).watch(started.session_id, interval));
        Ok(self.state())
    }

    async fn watch(self: Arc<Self>, session_id: String, interval: Duration) {
        loop {
            tokio::time::sleep(interval).await;
            let poll = self.auth.poll_session(&session_id).await;
            match poll.state {
                GitHubAuthSessionState::Pending => {}
                GitHubAuthSessionState::Authorized => {
                    self.set(GitHubConnectState::Connecting);
                    return self.bootstrap().await;
                }
                GitHubAuthSessionState::Failed => {
                    return self.set(GitHubConnectState::Failed {
                        message: poll
                            .error
                            .unwrap_or_else(|| could_not("sign in to GitHub").into()),
                    });
                }
            }
        }
    }

    pub(crate) fn adopt(self: &Arc<Self>, profile: Option<&str>) -> Result<GitHubConnectState> {
        if self.busy() {
            return Err(Refusal::new("qol-tray is still connecting.").into());
        }
        if let Some(name) = profile {
            self.host.switch(name)?;
            self.host.apply();
        }
        self.set(GitHubConnectState::Installing);
        tokio::spawn(Arc::clone(self).install());
        Ok(self.state())
    }

    async fn bootstrap(self: Arc<Self>) {
        let connected = self.sync.bootstrap_github_connect().await;
        self.arrive(connected.map(drop)).await;
    }

    async fn arrive(self: Arc<Self>, connected: Result<()>) {
        if let Err(error) = connected {
            return self.set(GitHubConnectState::Failed {
                message: could_not("connect to GitHub").caused_by(&error).into(),
            });
        }
        self.host.apply();
        if self.host.profile_count() > 1 {
            return self.set(GitHubConnectState::Choosing);
        }
        self.set(GitHubConnectState::Installing);
        self.install().await;
    }

    async fn install(self: Arc<Self>) {
        let failed = self.host.install_missing().await;
        if failed.is_empty() {
            return self.set(GitHubConnectState::Idle);
        }
        self.set(GitHubConnectState::Incomplete {
            message: format!("Not installed: {}", failed.join(", ")),
        });
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    struct FakeHost {
        profiles: usize,
        missing: Vec<String>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeHost {
        fn record(&self, call: &str) {
            self.calls.lock().push(call.to_string());
        }
    }

    impl ProfileHost for FakeHost {
        fn apply(&self) {
            self.record("apply");
        }

        fn profile_count(&self) -> usize {
            self.profiles
        }

        fn switch(&self, name: &str) -> Result<()> {
            self.record(&format!("switch {name}"));
            Ok(())
        }

        fn install_missing(&self) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + '_>> {
            self.record("install");
            let missing = self.missing.clone();
            Box::pin(async move { missing })
        }
    }

    struct Fixture {
        connect: Arc<GitHubConnect>,
        host: Arc<FakeHost>,
        _guard: crate::paths::TestPathRootGuard,
        _tmp: TempDir,
    }

    fn fixture(profiles: usize, missing: &[&str]) -> Fixture {
        let tmp = TempDir::new().unwrap();
        let guard = crate::paths::push_test_path_root(tmp.path());
        let host = Arc::new(FakeHost {
            profiles,
            missing: missing.iter().map(|id| id.to_string()).collect(),
            calls: Mutex::new(Vec::new()),
        });
        let sync = SyncService::new(crate::paths::plugins_dir().unwrap()).unwrap();
        let connect = Arc::new(GitHubConnect::new(
            Arc::new(GitHubAuthService::new()),
            Arc::new(sync),
            host.clone(),
        ));
        Fixture {
            connect,
            host,
            _guard: guard,
            _tmp: tmp,
        }
    }

    async fn settled(connect: &GitHubConnect) -> GitHubConnectState {
        tokio::time::timeout(Duration::from_secs(5), async {
            while connect.state() == GitHubConnectState::Installing {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        connect.state()
    }

    #[tokio::test]
    async fn a_sign_in_with_one_profile_installs_its_plugins() {
        let fixture = fixture(1, &[]);

        Arc::clone(&fixture.connect).arrive(Ok(())).await;

        assert_eq!(fixture.connect.state(), GitHubConnectState::Idle);
        assert_eq!(*fixture.host.calls.lock(), ["apply", "install"]);
    }

    #[tokio::test]
    async fn a_sign_in_with_several_profiles_installs_only_after_the_pick() {
        let fixture = fixture(2, &[]);
        let connect = &fixture.connect;

        Arc::clone(connect).arrive(Ok(())).await;

        assert_eq!(connect.state(), GitHubConnectState::Choosing);
        assert_eq!(*fixture.host.calls.lock(), ["apply"]);

        connect.adopt(Some("work")).unwrap();

        assert_eq!(settled(connect).await, GitHubConnectState::Idle);
        assert_eq!(
            *fixture.host.calls.lock(),
            ["apply", "switch work", "apply", "install"]
        );
    }

    #[tokio::test]
    async fn a_plugin_that_fails_to_install_is_named() {
        let fixture = fixture(1, &["plugin-a", "plugin-b"]);

        Arc::clone(&fixture.connect).arrive(Ok(())).await;

        assert_eq!(
            fixture.connect.state(),
            GitHubConnectState::Incomplete {
                message: "Not installed: plugin-a, plugin-b".to_string()
            }
        );
    }

    #[tokio::test]
    async fn a_failed_connect_touches_no_plugin() {
        let fixture = fixture(1, &[]);

        Arc::clone(&fixture.connect)
            .arrive(Err(anyhow::anyhow!("no access")))
            .await;

        assert_eq!(
            fixture.connect.state(),
            GitHubConnectState::Failed {
                message: "Could not connect to GitHub. Try again.".to_string()
            }
        );
        assert!(fixture.host.calls.lock().is_empty());
    }
}
