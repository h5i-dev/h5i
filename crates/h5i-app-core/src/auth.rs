//! Who sent a request: authentication, the same on every HTTP stack.
//!
//! An [`Authenticator`] turns a request's [`Credentials`] into a principal,
//! or a [`Refusal`]. The h1 server (`h5i-app-embedded`, on a device or on
//! tokio) and the axum adapter (`h5i-app-http`, feature `axum`) both show a
//! request to an authenticator through `Credentials`, so one authenticator
//! (a pre-shared key, signed device requests, bearer tokens) serves on
//! either. Authenticators are trusted (assumption A1): the kernel's theorems
//! are about the principal they return.
//!
//! `no_std`, no allocation.

/// What an [`Authenticator`] sees of a request.
pub trait Credentials {
    /// The first field named `name` (ASCII case-insensitive), without
    /// surrounding whitespace.
    fn header(&self, name: &[u8]) -> Option<&[u8]>;
    /// The method, as sent (`GET`, `POST`, …).
    fn method(&self) -> &[u8];
    /// The request target: the path, and the query after `?` if any.
    fn target(&self) -> &[u8];
    /// The body. The h1 server has it before authenticating; axum's
    /// extractor runs before the body is read and shows an empty one, so an
    /// authenticator that signs the body (`h5i-app-embedded`'s `HmacAuth`)
    /// refuses every request with a body there.
    fn body(&self) -> &[u8];
}

/// Room for a [`Refusal`]'s challenge.
pub const CHALLENGE: usize = 64;

/// Why a request was not authenticated: a status (401 or 403), a short
/// reason for the response body, and the `WWW-Authenticate` challenge, if
/// any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub reason: &'static str,
    challenge: [u8; CHALLENGE],
    /// Bytes of `challenge` used; 0 for none.
    len: u8,
}

impl Refusal {
    /// 401: no credentials, or wrong ones.
    pub const fn unauthorized(reason: &'static str) -> Refusal {
        Refusal { status: 401, reason, challenge: [0; CHALLENGE], len: 0 }
    }

    /// 403: valid credentials that may not do this.
    pub const fn forbidden(reason: &'static str) -> Refusal {
        Refusal { status: 403, reason, challenge: [0; CHALLENGE], len: 0 }
    }

    /// With `WWW-Authenticate: <challenge>`. A challenge over [`CHALLENGE`]
    /// bytes is left out rather than cut.
    pub fn with_challenge(mut self, challenge: &[u8]) -> Refusal {
        if challenge.len() <= CHALLENGE {
            self.challenge[..challenge.len()].copy_from_slice(challenge);
            self.len = challenge.len() as u8;
        }
        self
    }

    /// The `WWW-Authenticate` value, if any.
    pub fn challenge(&self) -> Option<&[u8]> {
        (self.len > 0).then(|| &self.challenge[..self.len as usize])
    }
}

/// Turns a request into the principal `P` its commands run as.
///
/// Object safe, so a server can hold `dyn Authenticator<P>`.
pub trait Authenticator<P> {
    fn authenticate(&self, req: &dyn Credentials) -> Result<P, Refusal>;
}

impl<P, A: Authenticator<P> + ?Sized> Authenticator<P> for &A {
    fn authenticate(&self, req: &dyn Credentials) -> Result<P, Refusal> {
        (**self).authenticate(req)
    }
}

/// Everyone, as one fixed principal: for routes any client may use.
pub struct Anyone<P>(pub P);

impl<P: Clone> Authenticator<P> for Anyone<P> {
    fn authenticate(&self, _: &dyn Credentials) -> Result<P, Refusal> {
        Ok(self.0.clone())
    }
}

/// `Authorization: Bearer <key>` against one pre-shared key, compared in
/// constant time, giving one fixed principal. The key crosses the link in
/// the clear on every request: use it only on a link nobody else can read
/// (a UART behind its gateway, a loopback socket); on a network use signed
/// requests (`h5i-app-embedded`'s `HmacAuth`) or tokens (`h5i-app-http`'s
/// `HmacAuth`).
pub struct PskAuth<P> {
    pub key: &'static [u8],
    pub principal: P,
}

impl<P: Clone> Authenticator<P> for PskAuth<P> {
    fn authenticate(&self, req: &dyn Credentials) -> Result<P, Refusal> {
        let refuse = |reason| Refusal::unauthorized(reason).with_challenge(b"Bearer");
        let Some(v) = req.header(b"authorization") else {
            return Err(refuse("missing authorization"));
        };
        let Some(tok) = v.strip_prefix(b"Bearer ") else {
            return Err(refuse("expected a bearer key"));
        };
        if ct_eq(tok, self.key) { Ok(self.principal.clone()) } else { Err(refuse("wrong key")) }
    }
}

/// Equal length and bytes, without an early exit on the first difference.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for i in 0..a.len() {
        d |= a[i] ^ b[i];
    }
    core::hint::black_box(d) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Req<'a>(&'a [(&'a [u8], &'a [u8])]);

    impl Credentials for Req<'_> {
        fn header(&self, name: &[u8]) -> Option<&[u8]> {
            self.0.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| *v)
        }
        fn method(&self) -> &[u8] {
            b"GET"
        }
        fn target(&self) -> &[u8] {
            b"/"
        }
        fn body(&self) -> &[u8] {
            b""
        }
    }

    #[test]
    fn psk() {
        let a = PskAuth { key: b"k", principal: 7u8 };
        assert_eq!(a.authenticate(&Req(&[(b"Authorization", b"Bearer k")])), Ok(7));
        for h in [&[][..], &[(&b"authorization"[..], &b"Bearer x"[..])], &[(b"authorization", b"Basic k")]] {
            let r = a.authenticate(&Req(h)).unwrap_err();
            assert_eq!((r.status, r.challenge()), (401, Some(&b"Bearer"[..])));
        }
    }

    #[test]
    fn challenges_that_do_not_fit_are_left_out() {
        assert_eq!(Refusal::unauthorized("x").with_challenge(&[b'a'; CHALLENGE + 1]).challenge(), None);
        assert_eq!(Refusal::unauthorized("x").with_challenge(&[b'a'; CHALLENGE]).challenge().map(<[u8]>::len), Some(CHALLENGE));
        assert_eq!(Refusal::forbidden("x").challenge(), None);
    }
}
