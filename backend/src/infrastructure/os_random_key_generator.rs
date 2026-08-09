use getrandom::getrandom;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::application::key_lifecycle_service::KeyMaterialGenerator;

/// 운영체제의 cryptographically secure random source를 사용하는 key generator입니다.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsRandomKeyGenerator;

impl KeyMaterialGenerator for OsRandomKeyGenerator {
    type Error = OsRandomKeyGeneratorError;

    fn generate(&self) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
        let mut material = Zeroizing::new([0_u8; 32]);
        getrandom(material.as_mut()).map_err(|_| OsRandomKeyGeneratorError::EntropyUnavailable)?;
        Ok(material)
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum OsRandomKeyGeneratorError {
    #[error("operating system cryptographic entropy is unavailable")]
    EntropyUnavailable,
}

#[cfg(test)]
mod tests {
    use crate::application::key_lifecycle_service::KeyMaterialGenerator;

    use super::OsRandomKeyGenerator;

    #[test]
    fn generates_nonzero_distinct_zeroizing_keys() {
        let generator = OsRandomKeyGenerator;
        let first = generator.generate().expect("first key");
        let second = generator.generate().expect("second key");

        assert_ne!(&*first, &[0_u8; 32]);
        assert_ne!(&*second, &[0_u8; 32]);
        assert_ne!(&*first, &*second);
    }
}
