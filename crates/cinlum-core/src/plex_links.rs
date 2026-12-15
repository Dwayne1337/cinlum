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

// A resource listing can advertise a machine more than once. Consolidate
// before storage, keeping the first verified route as the preferred one.
fn scoped_servers(
    servers: Vec<ServerConnection>,
    owner: &str,
    member: &str,
) -> Result<Vec<ServerConnection>> {
    let scope = crate::encoding::hex_lower(&Sha256::digest(format!("{owner}\0{member}")));
    let mut machines = std::collections::HashMap::<String, usize>::new();
    let mut result = Vec::<ServerConnection>::new();
    for mut server in servers {
        if server.machine_id.trim().is_empty() {
            return Err(CinlumError::Protocol {
                message: "Plex returned a server without a machine identifier.".into(),
            });
        }
        let mut routes = std::mem::take(&mut server.alternate_urls);
        let index = *machines
            .entry(server.machine_id.clone())
            .or_insert(result.len());
        if index == result.len() {
            // Different accounts and Home members may share the same machine.
            server.id = format!("plex-{scope}-{}", server.machine_id);
            server.is_owned &= member == owner;
            result.push(server);
        } else {
            let existing = &mut result[index];
            if existing.access_token != server.access_token || existing.user_id != server.user_id {
                return Err(CinlumError::Protocol {
                    message:
                        "Plex returned conflicting credentials for a server. Please reconnect."
                            .into(),
                });
            }
            existing.is_owned &= server.is_owned;
            if !existing.is_online && server.is_online {
                std::mem::swap(&mut existing.base_url, &mut server.base_url);
                existing
                    .alternate_urls
                    .retain(|url| url != &existing.base_url);
                existing.is_online = true;
            }
            routes.insert(0, server.base_url);
        }
        let existing = &mut result[index];
        for url in routes {
            if url != existing.base_url && !existing.alternate_urls.contains(&url) {
                existing.alternate_urls.push(url);
            }
        }
    }
    Ok(result)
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
        let servers = self
            .plex
            .discover_servers(&token, &link.local_profile)
            .await?;
        if servers.is_empty() {
            return Err(CinlumError::NotFound {
                message: "No servers were shared with this Plex profile. Choose another profile."
                    .into(),
            });
        }
        let servers = scoped_servers(servers, &link.owner.id, &member.id)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn resource(machine: &str, route: &str, online: bool) -> ServerConnection {
        ServerConnection {
            plex_linked: false,
            id: String::new(),
            name: machine.into(),
            server_type: ServerType::Plex,
            base_url: route.into(),
            alternate_urls: vec!["relay".into(), "relay".into()],
            access_token: "fixture".into(),
            user_id: None,
            machine_id: machine.into(),
            is_owned: true,
            is_online: online,
            profile_id: "default".into(),
        }
    }

    #[test]
    fn repeated_machines_keep_distinct_routes_and_member_scope() {
        let mut first = resource("one", "offline", false);
        first.alternate_urls.push("online".into());
        let mut later = resource("one", "online", true);
        later.alternate_urls.push("other".into());
        let servers = vec![first, resource("two", "second", true), later];
        let saved = scoped_servers(servers.clone(), "owner", "member").unwrap();
        assert_eq!(saved.len(), 2);
        assert!(saved[0].is_online);
        assert_eq!(saved[0].base_url, "online");
        assert_eq!(saved[0].alternate_urls, ["relay", "offline", "other"]);
        assert_eq!(saved[1].base_url, "second");
        assert_eq!(saved[1].alternate_urls, ["relay"]);
        assert_ne!(saved[0].id, saved[1].id);
        assert!(saved.iter().all(|server| !server.is_owned));
        let owned = scoped_servers(servers, "owner", "owner").unwrap();
        assert_ne!(saved[0].id, owned[0].id);
        assert!(owned[0].is_owned);
    }

    #[test]
    fn repeated_machine_credentials_must_agree_before_saving() {
        let first = resource("one", "local", true);
        let mut later = resource("one", "remote", true);
        later.access_token = "different".into();
        assert!(matches!(
            scoped_servers(vec![first, later], "owner", "owner"),
            Err(CinlumError::Protocol { .. })
        ));
    }
}
