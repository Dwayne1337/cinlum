//! A Plex Home member is a source selection, not a change of the local Cinlum user.
//! Keep pending authorization in memory until the member and server list are verified.
use super::*;
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};

enum LinkSource {
    SignIn(u64),
    Edit(String),
}

impl LinkSource {
    fn require_current(&self, session: &ProfileSession) -> Result<()> {
        if let Self::SignIn(attempt) = self
            && *attempt != session.plex_attempt
        {
            return Err(CinlumError::Auth {
                message: "This Plex sign-in was replaced.".into(),
            });
        }
        Ok(())
    }
}

#[derive(uniffi::Object)]
pub struct PlexLink {
    storage: std::sync::Weak<Storage>,
    local_profile: String,
    profile_revision: u64,
    source: LinkSource,
    committed: AtomicBool,
    owner: UserProfile,
    account_token: String,
    members: Vec<UserProfile>,
}

#[uniffi::export]
impl PlexLink {
    pub fn account_name(&self) -> String {
        self.owner.name.clone()
    }
    pub fn profiles(&self) -> Vec<UserProfile> {
        self.members.clone()
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl CinlumEngine {
    pub async fn poll_plex_link(&self, pin_id: i64) -> Result<Option<Arc<PlexLink>>> {
        let (context, attempt) = self.pending_plex_context(pin_id)?;
        let Some(token) = self.plex.poll_pin(pin_id).await? else {
            return Ok(None);
        };
        let link = self
            .prepare_plex_link_for_context(context.clone(), token, LinkSource::SignIn(attempt))
            .await?;
        self.finish_plex_pin(pin_id, &context, attempt)?;
        Ok(Some(link))
    }

    pub fn linked_plex_accounts(&self) -> Result<Vec<LinkedPlexAccount>> {
        self.storage
            .linked_plex_accounts(&self.storage.active_profile()?.id)
    }

    pub async fn edit_plex_link(&self, owner_id: String) -> Result<Arc<PlexLink>> {
        let context = self.profile_context()?;
        let (token, revision) = self.storage.link_account_session(&context.id, &owner_id)?;
        let link = self
            .prepare_plex_link_for_context(context, token, LinkSource::Edit(revision))
            .await?;
        if link.owner.id != owner_id {
            return Err(CinlumError::Auth {
                message: "Plex account changed. Please sign in again.".into(),
            });
        }
        Ok(link)
    }

    pub async fn select_plex_member(
        &self,
        link: Arc<PlexLink>,
        member_id: String,
        pin: Option<String>,
    ) -> Result<()> {
        let _guard = self.profile_switch.lock().await;
        if !link.storage.ptr_eq(&Arc::downgrade(&self.storage))
            || link.committed.load(Ordering::Acquire)
        {
            return Err(CinlumError::Auth {
                message: "Your session changed. Please reconnect.".into(),
            });
        }
        let context = ProfileContext {
            id: link.local_profile.clone(),
            revision: link.profile_revision,
        };
        {
            let session = self.profile_session.lock().unwrap();
            self.require_profile_context(&session, &context)?;
            link.source.require_current(&session)?;
        }
        let member = link
            .members
            .iter()
            .find(|p| p.id == member_id)
            .ok_or_else(|| CinlumError::Auth {
                message: "Choose a profile from this Plex account.".into(),
            })?;
        let token = self
            .plex
            .switch_home_user(&link.account_token, &member.id, pin.as_deref())
            .await?;
        let identity = self.plex.account_identity(&token).await?;
        if identity.id != member.id {
            return Err(CinlumError::Auth {
                message: "Plex returned a different profile. Your libraries have not changed."
                    .into(),
            });
        }
        let mut servers = self
            .plex
            .discover_servers(&token, &link.local_profile)
            .await?;
        if servers.is_empty() {
            return Err(CinlumError::NotFound {
                message: "No servers were shared with this Plex profile. Choose another profile."
                    .into(),
            });
        }
        // Two accounts may both have access to the same machine. Scope local IDs by
        // account and member; keep the real machine identifier for Plex requests.
        let scope = Sha256::digest(format!("{}\0{}", link.owner.id, member.id));
        for server in &mut servers {
            server.id = format!(
                "plex-{}-{}",
                crate::encoding::hex_lower(&scope),
                server.machine_id
            );
            server.is_owned &= member.id == link.owner.id;
        }
        let session = self.profile_session.lock().unwrap();
        self.require_profile_context(&session, &context)?;
        link.source.require_current(&session)?;
        self.storage
            .commit_plex_link(crate::storage::PlexLinkUpdate {
                local: &link.local_profile,
                owner: &link.owner,
                account_token: &link.account_token,
                member,
                member_token: &token,
                servers: &servers,
                expected_revision: match &link.source {
                    LinkSource::SignIn(_) => None,
                    LinkSource::Edit(revision) => Some(revision),
                },
            })?;
        // Selection is serialized above. Failed PINs, network requests and
        // commits leave the handle retryable; success consumes it exactly once.
        link.committed.store(true, Ordering::Release);
        Ok(())
    }
}

impl CinlumEngine {
    #[cfg(test)]
    pub(super) async fn prepare_plex_link(
        &self,
        local_profile: String,
        account_token: String,
    ) -> Result<Arc<PlexLink>> {
        let (context, attempt) = self.begin_sign_in(SignInProvider::Plex)?;
        if context.id != local_profile {
            return Err(CinlumError::Auth {
                message: "Your profile changed. Please try again.".into(),
            });
        }
        self.prepare_plex_link_for_context(context, account_token, LinkSource::SignIn(attempt))
            .await
    }

    async fn prepare_plex_link_for_context(
        &self,
        context: ProfileContext,
        account_token: String,
        source: LinkSource,
    ) -> Result<Arc<PlexLink>> {
        let owner = self.plex.account_identity(&account_token).await?;
        let members = self.plex.get_home_users(&account_token).await?;
        if members.is_empty() {
            return Err(CinlumError::Auth {
                message: "Plex returned no profiles. Please sign in again.".into(),
            });
        }
        let session = self.profile_session.lock().unwrap();
        self.require_profile_context(&session, &context)?;
        source.require_current(&session)?;
        Ok(Arc::new(PlexLink {
            storage: Arc::downgrade(&self.storage),
            local_profile: context.id,
            profile_revision: context.revision,
            source,
            committed: AtomicBool::new(false),
            owner,
            account_token,
            members,
        }))
    }
}

impl CinlumEngine {
    pub(super) fn plex_session(&self, server: &ServerConnection) -> Result<Option<String>> {
        match self.storage.server_link(server)? {
            Some((_, _, token)) => Ok(Some(token)),
            None => Ok(None),
        }
    }
    pub(super) fn plex_owner(&self, server: &ServerConnection) -> Result<Option<(String, String)>> {
        match self.storage.server_link(server)? {
            Some((token, owner, _)) => Ok(Some((token, owner))),
            None => Ok(None),
        }
    }
}
