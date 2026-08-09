use getrandom::getrandom;
use thiserror::Error;

use crate::application::key_provisioning_challenge::ProvisioningChallengeGenerator;

/// 운영체제 CSPRNG로 one-time provisioning challenge ID를 생성합니다.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsRandomChallengeGenerator;

impl ProvisioningChallengeGenerator for OsRandomChallengeGenerator {
    type Error = OsRandomChallengeGeneratorError;

    fn generate(&self) -> Result<[u8; 32], Self::Error> {
        let mut challenge = [0_u8; 32];
        getrandom(&mut challenge)
            .map_err(|_| OsRandomChallengeGeneratorError::EntropyUnavailable)?;
        Ok(challenge)
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum OsRandomChallengeGeneratorError {
    #[error("operating system cryptographic entropy is unavailable")]
    EntropyUnavailable,
}

#[cfg(test)]
mod tests {
    use crate::application::key_provisioning_challenge::ProvisioningChallengeGenerator;

    use super::OsRandomChallengeGenerator;

    #[test]
    fn generates_nonzero_distinct_challenge_ids() {
        let generator = OsRandomChallengeGenerator;
        let first = generator.generate().expect("first challenge");
        let second = generator.generate().expect("second challenge");

        assert_ne!(first, [0_u8; 32]);
        assert_ne!(second, [0_u8; 32]);
        assert_ne!(first, second);
    }
}
