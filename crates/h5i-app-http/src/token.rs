//! Bearer tokens: `v1.<tenant>.<user>.<expiry-unix>.<hex hmac-sha256>`, sent
//! as `Authorization: Bearer <token>`. Parsing is verified
//! (`h5i-app-token/proofs`); the MAC check and the expiry are trusted.

use std::time::{SystemTime, UNIX_EPOCH};

use h5i_app_core::auth::{Authenticator, Credentials, Refusal, ct_eq};

type MakePrincipal<P> = Box<dyn Fn(u64, u64) -> P + Send + Sync>;

/// Issues and verifies tokens, giving the principal of their tenant and
/// user. An [`Authenticator`], so it serves on the h1 server and on axum.
pub struct HmacAuth<P> {
    secret: Vec<u8>,
    principal: MakePrincipal<P>,
    scheme: &'static str,
    anonymous: Option<P>,
}

impl<P> HmacAuth<P> {
    /// `principal` runs once per request, before any retry, so it can carry
    /// per-request inputs like a random slug (not the time: the engine reads
    /// that per attempt for `TransactionalKernel::stamp`). Expiry uses the system clock.
    pub fn new(secret: impl Into<Vec<u8>>, principal: impl Fn(u64, u64) -> P + Send + Sync + 'static) -> Self {
        HmacAuth { secret: secret.into(), principal: Box::new(principal), scheme: "Bearer", anonymous: None }
    }

    /// Accept `Authorization: <scheme> <token>` instead of `Bearer`.
    pub fn with_scheme(mut self, scheme: &'static str) -> Self {
        self.scheme = scheme;
        self
    }

    /// Requests without an `Authorization` header act as `p`.
    pub fn or_anonymous(mut self, p: P) -> Self {
        self.anonymous = Some(p);
        self
    }

    pub(crate) fn tag(&self, payload: &[u8]) -> Vec<u8> {
        libcrux_hmac::hmac(libcrux_hmac::Algorithm::Sha256, &self.secret, payload, None)
    }

    /// A token that expires `ttl_secs` from now. The expiry saturates at
    /// `u64::MAX` instead of overflowing.
    pub fn issue(&self, tenant: u64, user: u64, ttl_secs: u64) -> String {
        let payload = h5i_app_token::encode_payload(tenant, user, now().saturating_add(ttl_secs));
        let token = h5i_app_token::join(&payload, &self.tag(&payload));
        String::from_utf8(token).expect("tokens are ascii")
    }

    /// The tenant and user of a valid token.
    pub fn verify(&self, token: &[u8]) -> Result<(u64, u64), &'static str> {
        let t = h5i_app_token::parse(token).ok_or("malformed token")?;
        if !ct_eq(&self.tag(&t.payload), &t.sig) {
            return Err("bad signature");
        }
        if t.exp < now() {
            return Err("token expired");
        }
        Ok((t.tenant, t.user))
    }
}

impl<P: Clone> Authenticator<P> for HmacAuth<P> {
    fn authenticate(&self, req: &dyn Credentials) -> Result<P, Refusal> {
        let refuse = |reason| Refusal::unauthorized(reason).with_challenge(self.scheme.as_bytes());
        let Some(h) = req.header(b"authorization") else {
            return self.anonymous.clone().ok_or_else(|| refuse("missing authorization"));
        };
        let token = h
            .strip_prefix(self.scheme.as_bytes())
            .and_then(|t| t.strip_prefix(b" "))
            .ok_or_else(|| refuse("wrong authorization scheme"))?;
        let (tenant, user) = self.verify(token).map_err(refuse)?;
        Ok((self.principal)(tenant, user))
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Headers(Vec<(&'static [u8], Vec<u8>)>);

    impl Credentials for Headers {
        fn header(&self, name: &[u8]) -> Option<&[u8]> {
            self.0.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| &v[..])
        }
        fn method(&self) -> &[u8] {
            b"POST"
        }
        fn target(&self) -> &[u8] {
            b"/rpc"
        }
        fn body(&self) -> &[u8] {
            b""
        }
    }

    fn auth(value: &str) -> Headers {
        Headers(vec![(b"Authorization", value.as_bytes().to_vec())])
    }

    fn hmac(secret: &str) -> HmacAuth<(u64, u64)> {
        HmacAuth::new(secret, |t, u| (t, u))
    }

    fn signed(a: &HmacAuth<(u64, u64)>, tenant: u64, user: u64, exp: u64) -> String {
        let payload = h5i_app_token::encode_payload(tenant, user, exp);
        String::from_utf8(h5i_app_token::join(&payload, &a.tag(&payload))).unwrap()
    }

    #[test]
    fn issued_tokens_authenticate() {
        let a = hmac("secret");
        let t = a.issue(3, 4, 60);
        assert_eq!(a.verify(t.as_bytes()).unwrap(), (3, 4));
        assert_eq!(a.authenticate(&auth(&format!("Bearer {t}"))).unwrap(), (3, 4));
    }

    #[test]
    fn ttl_saturates() {
        // `now() + u64::MAX` overflowed: a panic with overflow checks, else an
        // expiry in the past.
        let a = hmac("secret");
        let t = a.issue(1, 2, u64::MAX);
        assert_eq!(h5i_app_token::parse(t.as_bytes()).unwrap().exp, u64::MAX);
        assert_eq!(a.verify(t.as_bytes()).unwrap(), (1, 2));
    }

    #[test]
    fn rejects_bad_tokens() {
        let a = hmac("secret");
        let t = a.issue(1, 2, 60);
        assert_eq!(hmac("other").verify(t.as_bytes()), Err("bad signature"));
        assert_eq!(a.verify(t.replacen("v1.1.", "v1.9.", 1).as_bytes()), Err("bad signature"));
        assert_eq!(a.verify(signed(&a, 1, 2, now() - 1).as_bytes()), Err("token expired"));
        assert_eq!(a.verify(&t.as_bytes()[..t.rfind('.').unwrap()]), Err("malformed token"));
    }

    #[test]
    fn authorization_header() {
        let a = hmac("secret");
        let t = a.issue(1, 2, 60);
        let r = a.authenticate(&Headers(vec![])).unwrap_err();
        assert_eq!((r.status, r.challenge()), (401, Some(&b"Bearer"[..])));
        assert!(a.authenticate(&auth(&format!("Token {t}"))).is_err());
        let token_scheme = hmac("secret").with_scheme("Token");
        assert_eq!(token_scheme.authenticate(&auth(&format!("Token {t}"))).unwrap(), (1, 2));
        // Anonymous access covers a missing header only, never a bad one.
        let anon = hmac("secret").or_anonymous((0, 0));
        assert_eq!(anon.authenticate(&Headers(vec![])).unwrap(), (0, 0));
        assert!(anon.authenticate(&auth("Bearer v1.1.2.3.00")).is_err());
    }
}
