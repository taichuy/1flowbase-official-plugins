use crate::{Failure, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

pub fn token() -> Result<String> {
    let mut bytes = [0u8; 32];
    #[cfg(unix)]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .map_err(|_| Failure("github_entropy_unavailable"))?;
    }
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(
                handle: *mut std::ffi::c_void,
                buf: *mut u8,
                len: u32,
                flags: u32,
            ) -> i32;
        }
        // BCRYPT_USE_SYSTEM_PREFERRED_RNG accepts a null handle and fills the supplied buffer.
        if unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), 32, 2) } != 0 {
            return Err(Failure("github_entropy_unavailable"));
        }
    }
    #[cfg(not(any(unix, windows)))]
    compile_error!("implement OS entropy for this target");
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn hash(input: &str) -> String {
    URL_SAFE_NO_PAD.encode(runtime_extension_sdk::sha256_digest(input.as_bytes()))
}

#[test]
fn nist_sha256_examples() {
    for (message, digest) in [
        (
            "abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
    ] {
        assert_eq!(
            runtime_extension_sdk::sha256_digest(message.as_bytes())
                .map(|b| format!("{b:02x}"))
                .concat(),
            digest
        );
    }
}
