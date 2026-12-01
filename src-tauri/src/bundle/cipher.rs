use super::Result;

pub(super) struct Cipher;

impl Cipher {
    pub(super) fn new(_header: &[u8]) -> Result<Self> {
        Err("Bundle encryption support is disabled in this edition.".into())
    }

    pub(super) fn transform(&self, _bytes: &mut [u8], _block: usize, _decrypt: bool) -> Result<()> {
        Err("Bundle encryption support is disabled in this edition.".into())
    }
}
