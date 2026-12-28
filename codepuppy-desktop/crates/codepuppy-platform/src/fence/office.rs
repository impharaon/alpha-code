//! The socket an office program listens at, which it does not start without: a second one for the same settings finds
//! the first by it and hands it its documents. Those of the user's own one stay the user's, as in the released client
//! (rule N5 of `packages/ext/host/main/process-fence-profile.ts`).

use std::path::Path;

use super::{FenceCompileError, FenceField, real_path};

/// Where the program puts its sockets, by the real path the fence knows.
const SOCKETS: &str = "/private/tmp";
/// The settings of the program as the user starts it, below the home.
const SETTINGS: &str = "Library/Application Support/LibreOffice/4";

/// Lets office programs in the fence listen, and nobody connect to one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeSockets {
    /// The user the programs run as. The name of a socket has the number.
    pub user: u32,
    /// The settings of the user's own office program, by their real path. What is listened at for those stays closed,
    /// and is not removed.
    pub own_settings: String,
}

impl OfficeSockets {
    /// Those of the user whose home is `home`, who owns `folder`. `None` where nothing of this is known.
    #[cfg(unix)]
    pub fn of(folder: &Path, home: &Path) -> Option<Self> {
        let user = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(folder).ok()?);
        // The program follows every link before it names its socket.
        Some(Self { user, own_settings: real_path(home.join(SETTINGS).to_str()?)? })
    }

    #[cfg(not(unix))]
    pub fn of(_folder: &Path, _home: &Path) -> Option<Self> {
        None
    }

    pub(super) fn rules(&self) -> Result<[String; 3], FenceCompileError> {
        if !Path::new(&self.own_settings).is_absolute() {
            return Err(FenceCompileError::NotPosixAbsolute { field: FenceField::UnixSocket, index: 0 });
        }
        let own = format!("{SOCKETS}/{}", socket_name(self.user, &self.own_settings));
        let every = format!("^{SOCKETS}/OSL_PIPE_{}_SingleOfficeIPC_[0-9a-f]+$", self.user);
        Ok([
            format!("(allow network-bind network-inbound (local unix-socket (path-regex #\"{every}\")))"),
            format!("(deny network-bind network-inbound (local unix-socket (path-literal \"{own}\")))"),
            format!("(deny file-write-unlink (literal \"{own}\"))"),
        ])
    }
}

/// What LibreOffice 26.8.3 calls the socket for the settings at `settings`, a real path: the digest of their address in
/// UTF-16, with every byte written without a leading zero.
fn socket_name(user: u32, settings: &str) -> String {
    let mut address = String::from("file://");
    for byte in settings.bytes() {
        if byte.is_ascii_alphanumeric() || b"!$&'()*+,-./:=@_~".contains(&byte) {
            address.push(char::from(byte));
        } else {
            address += &format!("%{byte:02X}");
        }
    }
    let address: Vec<u8> = address.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let digest: String = md5(&address).iter().map(|byte| format!("{byte:x}")).collect();
    format!("OSL_PIPE_{user}_SingleOfficeIPC_{digest}")
}

/// MD5 of `bytes` (RFC 1321). It only finds out a name another program gives; nothing relies on it being safe.
fn md5(bytes: &[u8]) -> [u8; 16] {
    const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut padded = bytes.to_vec();
    padded.push(0x80);
    padded.resize(padded.len().next_multiple_of(64), 0);
    if padded.len() - bytes.len() < 9 {
        padded.resize(padded.len() + 64, 0);
    }
    let end = padded.len() - 8;
    padded[end..].copy_from_slice(&(bytes.len() as u64).wrapping_mul(8).to_le_bytes());
    let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for block in padded.as_chunks::<64>().0 {
        let words = block.as_chunks::<4>().0;
        let [mut a, mut b, mut c, mut d] = state;
        for step in 0..64_u32 {
            let at = step as usize;
            let (mixed, of) = match at / 16 {
                0 => ((b & c) | (!b & d), at),
                1 => ((d & b) | (!d & c), (5 * at + 1) % 16),
                2 => (b ^ c ^ d, (3 * at + 5) % 16),
                _ => (c ^ (b | !d), (7 * at) % 16),
            };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let constant = (f64::from(step + 1).sin().abs() * 4_294_967_296.0) as u32;
            let sum = a.wrapping_add(mixed).wrapping_add(constant).wrapping_add(u32::from_le_bytes(words[of]));
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(sum.rotate_left(TURNS[at / 16][at % 4]));
        }
        for (kept, new) in state.iter_mut().zip([a, b, c, d]) {
            *kept = kept.wrapping_add(new);
        }
    }
    let mut digest = [0; 16];
    for (part, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *part = word.to_le_bytes();
    }
    digest
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The names are those LibreOffice 26.8.3 really used for these homes
    /// (`packages/ui-mac/src/main/process-fence-profile.test.ts`): the third has bytes below 0x10.
    #[test]
    fn the_socket_of_the_users_own_program_is_known_by_its_settings() {
        for (home, digest) in [
            ("/private/tmp/lo1761-cap/home-ascii", "544bb8688380f4abd07fb835db5f64cb"),
            ("/private/tmp/lo1761-cap/用户 目录;x/home", "d6c4244ec5cd23e4ee169d76abd7daee"),
            ("/private/tmp/lo1761-cap/家 0;z", "d630e8a40bef033169add33ca795c25"),
        ] {
            let settings = format!("{home}/Library/Application Support/LibreOffice/4");
            assert_eq!(socket_name(501, &settings), format!("OSL_PIPE_501_SingleOfficeIPC_{digest}"));
        }
        let hex = |bytes: &[u8]| md5(bytes).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        assert_eq!(hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&[b'a'; 119]), "8a7bd0732ed6a28ce75f6dabc90e1613");
        assert_eq!(hex(&[b'a'; 120]), "5f61c0ccad4cac44c75ff505e1f1e537");
    }

    #[test]
    fn only_the_name_of_the_socket_is_told_and_no_path_of_the_user() {
        let own_settings = String::from("/Users/a\"b;c/Library/Application Support/LibreOffice/4");
        let rules = OfficeSockets { user: 501, own_settings }.rules().unwrap();
        assert_eq!(
            rules[0],
            "(allow network-bind network-inbound (local unix-socket (path-regex \
             #\"^/private/tmp/OSL_PIPE_501_SingleOfficeIPC_[0-9a-f]+$\")))"
        );
        assert!(rules.iter().all(|rule| !rule.contains("Users")));
        let relative = OfficeSockets { user: 501, own_settings: String::from("LibreOffice/4") };
        assert!(relative.rules().is_err());
    }
}
