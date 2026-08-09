use std::error::Error as StdError;

use zeroize::Zeroizing;

/// Local provisioning authentication token을 secure storage에서 읽는 application port입니다.
///
/// 읽기는 blocking I/O일 수 있으므로 async adapter가 executor thread에서 직접 호출하면 안 됩니다.
pub trait LocalProvisioningTokenSource: Clone + Send + Sync + 'static {
    type Error: StdError + Send + Sync + 'static;

    /// # Errors
    ///
    /// token이 아직 bootstrap되지 않았거나 secure storage를 사용할 수 없으면 오류를 반환합니다.
    fn load(&self) -> Result<Zeroizing<[u8; 32]>, Self::Error>;
}
