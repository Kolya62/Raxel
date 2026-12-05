// SPDX-License-Identifier: GPL-3.0-or-later

//! NTLMv2 authentication messages ([MS-NLMP]), sent as raw NTLMSSP tokens.

use hmac::{Hmac, KeyInit, Mac};
use md4::{Digest, Md4};
use md5::Md5;

type HmacMd5 = Hmac<Md5>;

const SIG: &[u8; 8] = b"NTLMSSP\0";

const NEGOTIATE_UNICODE: u32 = 0x0000_0001;
const REQUEST_TARGET: u32 = 0x0000_0004;
const NEGOTIATE_SIGN: u32 = 0x0000_0010;
const NEGOTIATE_NTLM: u32 = 0x0000_0200;
const NEGOTIATE_ALWAYS_SIGN: u32 = 0x0000_8000;
const NEGOTIATE_EXTENDED_SESSIONSECURITY: u32 = 0x0008_0000;
const NEGOTIATE_TARGET_INFO: u32 = 0x0080_0000;
const NEGOTIATE_VERSION: u32 = 0x0200_0000;
const NEGOTIATE_128: u32 = 0x2000_0000;
const NEGOTIATE_56: u32 = 0x8000_0000;

const FLAGS: u32 = NEGOTIATE_UNICODE
    | REQUEST_TARGET
    | NEGOTIATE_SIGN
    | NEGOTIATE_NTLM
    | NEGOTIATE_ALWAYS_SIGN
    | NEGOTIATE_EXTENDED_SESSIONSECURITY
    | NEGOTIATE_TARGET_INFO
    | NEGOTIATE_VERSION
    | NEGOTIATE_128
    | NEGOTIATE_56;

/// Windows 10 / NTLM revision 15, as most clients report.
const VERSION: [u8; 8] = [10, 0, 0x61, 0x4a, 0, 0, 0, 15];

const AV_EOL: u16 = 0;
const AV_FLAGS: u16 = 6;
const AV_TIMESTAMP: u16 = 7;

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect()
}

fn hmac_md5(key: &[u8], parts: &[&[u8]]) -> [u8; 16] {
    let mut m = <HmacMd5 as KeyInit>::new_from_slice(key).expect("hmac key");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// Type 1 (NEGOTIATE) message.
pub fn negotiate() -> Vec<u8> {
    let mut m = Vec::with_capacity(40);
    m.extend_from_slice(SIG);
    m.extend_from_slice(&1u32.to_le_bytes());
    m.extend_from_slice(&FLAGS.to_le_bytes());
    m.extend_from_slice(&[0u8; 16]); // empty domain + workstation fields
    m.extend_from_slice(&VERSION);
    m
}

pub struct Challenge {
    pub raw: Vec<u8>,
    pub flags: u32,
    pub server_challenge: [u8; 8],
    pub target_info: Vec<u8>,
}

/// Parses a Type 2 (CHALLENGE) message.
pub fn parse_challenge(b: &[u8]) -> Option<Challenge> {
    if b.len() < 48 || &b[..8] != SIG || u32::from_le_bytes(b[8..12].try_into().ok()?) != 2 {
        return None;
    }
    let flags = u32::from_le_bytes(b[20..24].try_into().ok()?);
    let server_challenge: [u8; 8] = b[24..32].try_into().ok()?;
    let ti_len = u16::from_le_bytes(b[40..42].try_into().ok()?) as usize;
    let ti_off = u32::from_le_bytes(b[44..48].try_into().ok()?) as usize;
    let target_info = b.get(ti_off..ti_off + ti_len)?.to_vec();
    Some(Challenge { raw: b.to_vec(), flags, server_challenge, target_info })
}

/// Iterates AV_PAIRs: (id, value).
fn av_pairs(ti: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= ti.len() {
        let id = u16::from_le_bytes([ti[i], ti[i + 1]]);
        let len = u16::from_le_bytes([ti[i + 2], ti[i + 3]]) as usize;
        if id == AV_EOL || i + 4 + len > ti.len() {
            break;
        }
        out.push((id, &ti[i + 4..i + 4 + len]));
        i += 4 + len;
    }
    out
}

pub struct Authenticate {
    pub message: Vec<u8>,
    /// Key used for signing (ExportedSessionKey).
    pub session_key: [u8; 16],
}

/// Builds the Type 3 (AUTHENTICATE) message. `user` may be `DOMAIN\user` or `user@domain`.
pub fn authenticate(negotiate_msg: &[u8], ch: &Challenge, user: &str, password: &str, client_challenge: [u8; 8]) -> Authenticate {
    let (domain, name) = match user.split_once('\\') {
        Some((d, u)) => (d.to_owned(), u.to_owned()),
        None => match user.split_once('@') {
            Some((u, d)) => (d.to_owned(), u.to_owned()),
            None => (String::new(), user.to_owned()),
        },
    };

    let nt_hash: [u8; 16] = Md4::digest(utf16(password)).into();
    let ntowf = hmac_md5(&nt_hash, &[&utf16(&(name.to_uppercase() + &domain))]);

    let pairs = av_pairs(&ch.target_info);
    let server_time = pairs.iter().find(|(id, _)| *id == AV_TIMESTAMP).map(|(_, v)| v.to_vec());
    let timestamp = server_time.clone().unwrap_or_else(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let ft = (now.as_nanos() / 100) as u64 + 116_444_736_000_000_000;
        ft.to_le_bytes().to_vec()
    });
    let with_mic = server_time.is_some();

    // Target info echoed back, with MsvAvFlags announcing a MIC when we send one.
    let mut ti = Vec::new();
    let mut flags_present = false;
    for (id, v) in &pairs {
        let mut v = v.to_vec();
        if *id == AV_FLAGS && with_mic && v.len() == 4 {
            let f = u32::from_le_bytes(v[..4].try_into().unwrap()) | 0x2;
            v = f.to_le_bytes().to_vec();
            flags_present = true;
        }
        ti.extend_from_slice(&id.to_le_bytes());
        ti.extend_from_slice(&(v.len() as u16).to_le_bytes());
        ti.extend_from_slice(&v);
    }
    if with_mic && !flags_present {
        ti.extend_from_slice(&AV_FLAGS.to_le_bytes());
        ti.extend_from_slice(&4u16.to_le_bytes());
        ti.extend_from_slice(&2u32.to_le_bytes());
    }
    ti.extend_from_slice(&[0, 0, 0, 0]); // MsvAvEOL

    let mut temp = vec![1, 1, 0, 0, 0, 0, 0, 0];
    temp.extend_from_slice(&timestamp);
    temp.extend_from_slice(&client_challenge);
    temp.extend_from_slice(&[0, 0, 0, 0]);
    temp.extend_from_slice(&ti);
    temp.extend_from_slice(&[0, 0, 0, 0]);

    let nt_proof = hmac_md5(&ntowf, &[&ch.server_challenge, &temp]);
    let mut nt_resp = nt_proof.to_vec();
    nt_resp.extend_from_slice(&temp);
    let lm_resp = if with_mic {
        vec![0u8; 24]
    } else {
        let mut v = hmac_md5(&ntowf, &[&ch.server_challenge, &client_challenge]).to_vec();
        v.extend_from_slice(&client_challenge);
        v
    };
    let session_key = hmac_md5(&ntowf, &[&nt_proof]);

    let domain_b = utf16(&domain);
    let user_b = utf16(&name);
    let ws_b = utf16("RAXEL");
    let flags = FLAGS & (ch.flags | NEGOTIATE_VERSION);

    // Header (88 bytes incl. version + MIC), then payload.
    let mut m = vec![0u8; 88];
    m[..8].copy_from_slice(SIG);
    m[8..12].copy_from_slice(&3u32.to_le_bytes());
    let field = |m: &mut Vec<u8>, at: usize, data: &[u8]| {
        let off = m.len() as u32;
        m[at..at + 2].copy_from_slice(&(data.len() as u16).to_le_bytes());
        m[at + 2..at + 4].copy_from_slice(&(data.len() as u16).to_le_bytes());
        m[at + 4..at + 8].copy_from_slice(&off.to_le_bytes());
        m.extend_from_slice(data);
    };
    field(&mut m, 12, &lm_resp);
    field(&mut m, 20, &nt_resp);
    field(&mut m, 28, &domain_b);
    field(&mut m, 36, &user_b);
    field(&mut m, 44, &ws_b);
    field(&mut m, 52, &[]);
    m[60..64].copy_from_slice(&flags.to_le_bytes());
    m[64..72].copy_from_slice(&VERSION);
    if with_mic {
        let mic = hmac_md5(&session_key, &[negotiate_msg, &ch.raw, &m]);
        m[72..88].copy_from_slice(&mic);
    }
    Authenticate { message: m, session_key }
}

/// Finds the NTLMSSP message inside a SPNEGO blob (or a raw one).
pub fn find_ntlmssp(blob: &[u8]) -> Option<&[u8]> {
    let i = blob.windows(8).position(|w| w == SIG)?;
    Some(&blob[i..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test vectors from [MS-NLMP] 4.2.4 (NTLMv2).
    #[test]
    fn ntlmv2_vectors() {
        let nt_hash: [u8; 16] = Md4::digest(utf16("Password")).into();
        let ntowf = hmac_md5(&nt_hash, &[&utf16("USERDomain")]);
        assert_eq!(ntowf, [0x0c, 0x86, 0x8a, 0x40, 0x3b, 0xfd, 0x7a, 0x93, 0xa3, 0x00, 0x1e, 0xf2, 0x2e, 0xf0, 0x2e, 0x3f]);
        let sc = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        let cc = [0xaa; 8];
        let lm = hmac_md5(&ntowf, &[&sc, &cc]);
        assert_eq!(lm, [0x86, 0xc3, 0x50, 0x97, 0xac, 0x9c, 0xec, 0x10, 0x25, 0x54, 0x76, 0x4a, 0x57, 0xcc, 0xcc, 0x19]);
        assert!(find_ntlmssp(&negotiate()).is_some());
    }
}
