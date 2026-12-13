use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use thiserror::Error;
use zeroize::Zeroizing;

use super::{TokenDigest, WebAccess, token_digest};

pub(crate) const SESSION_TTL: Duration = Duration::from_secs(8 * 60 * 60);
const MAX_SESSIONS: usize = 256;

#[derive(Clone, Default)]
pub(crate) struct WebSessions(Arc<Mutex<HashMap<TokenDigest, Session>>>);

impl fmt::Debug for WebSessions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WebSessions")
            .finish_non_exhaustive()
    }
}

struct Session {
    access: WebAccess,
    expires: Instant,
}

#[derive(Clone, Copy, Debug, Error)]
pub(crate) enum SessionError {
    #[error("web session is unavailable or does not match the requested account")]
    Invalid,
    #[error("web session capacity is exhausted")]
    Capacity,
    #[error("web session service is unavailable")]
    Unavailable,
}

impl WebSessions {
    pub(crate) fn issue(
        &self,
        access: WebAccess,
        previous: Option<&str>,
    ) -> Result<Zeroizing<String>, SessionError> {
        let mut random = Zeroizing::new([0; 32]);
        getrandom::getrandom(random.as_mut()).map_err(|_| SessionError::Unavailable)?;
        let token = Zeroizing::new(hex::encode(random.as_ref()));
        let key = token_digest(&token).ok_or(SessionError::Unavailable)?;
        let previous = previous.and_then(token_digest);
        let mut sessions = self.0.lock().map_err(|_| SessionError::Unavailable)?;
        let now = Instant::now();
        sessions.retain(|_, session| session.expires > now);
        let replace = previous.filter(|key| sessions.contains_key(key));
        if sessions.len() >= MAX_SESSIONS && replace.is_none() {
            return Err(SessionError::Capacity);
        }
        if sessions.contains_key(&key) {
            return Err(SessionError::Unavailable);
        }
        if let Some(previous) = replace {
            sessions.remove(&previous);
        }
        sessions.insert(
            key,
            Session {
                access,
                expires: now + SESSION_TTL,
            },
        );
        Ok(token)
    }

    pub(crate) fn resolve(
        &self,
        token: &str,
        expected_account: Option<&str>,
    ) -> Result<WebAccess, SessionError> {
        let key = token_digest(token).ok_or(SessionError::Invalid)?;
        let sessions = self.0.lock().map_err(|_| SessionError::Unavailable)?;
        let session = sessions
            .get(&key)
            .filter(|session| session.expires > Instant::now())
            .ok_or(SessionError::Invalid)?;
        session.check_account(expected_account)?;
        Ok(session.access.clone())
    }

    pub(crate) fn revoke(
        &self,
        token: Option<&str>,
        expected_account: Option<&str>,
    ) -> Result<(), SessionError> {
        let Some(key) = token.and_then(token_digest) else {
            return Ok(());
        };
        let mut sessions = self.0.lock().map_err(|_| SessionError::Unavailable)?;
        if let Some(session) = sessions.get(&key) {
            session.check_account(expected_account)?;
            sessions.remove(&key);
        }
        Ok(())
    }
}

impl Session {
    fn check_account(&self, expected: Option<&str>) -> Result<(), SessionError> {
        if expected.is_some_and(|expected| expected != self.access.id) {
            Err(SessionError::Invalid)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Instant, MAX_SESSIONS, Session, SessionError, WebAccess, WebSessions, token_digest,
    };
    use crate::application::web_access::Role;

    fn editor() -> WebAccess {
        WebAccess {
            id: "editor".to_owned(),
            role: Role::Editor,
            root: None,
        }
    }

    #[test]
    fn replacing_current_session_at_capacity_does_not_revoke_other_sessions() {
        let sessions = WebSessions::default();
        let previous = sessions.issue(editor(), None).unwrap();
        let unrelated = sessions.issue(editor(), None).unwrap();
        for _ in 2..MAX_SESSIONS {
            sessions.issue(editor(), None).unwrap();
        }
        assert!(matches!(
            sessions.issue(editor(), None),
            Err(SessionError::Capacity)
        ));
        let replacement = sessions.issue(editor(), Some(&previous)).unwrap();
        assert!(matches!(
            sessions.resolve(&previous, None),
            Err(SessionError::Invalid)
        ));
        assert!(sessions.resolve(&replacement, Some("editor")).is_ok());
        assert!(matches!(
            sessions.revoke(Some(&replacement), Some("reader")),
            Err(SessionError::Invalid)
        ));
        assert!(sessions.resolve(&replacement, None).is_ok());
        assert!(sessions.resolve(&unrelated, None).is_ok());
    }

    #[test]
    fn expired_sessions_are_neither_resolved_nor_counted_toward_capacity() {
        let sessions = WebSessions::default();
        let expired = "a".repeat(64);
        sessions.0.lock().unwrap().insert(
            token_digest(&expired).unwrap(),
            Session {
                access: editor(),
                expires: Instant::now(),
            },
        );
        assert!(matches!(
            sessions.resolve(&expired, None),
            Err(SessionError::Invalid)
        ));
        sessions.issue(editor(), None).unwrap();
        assert_eq!(sessions.0.lock().unwrap().len(), 1);
    }
}
