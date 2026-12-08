//! Ağ yığını (Aşama 12'de doldurulacak).

use alloc::sync::Arc;

use larp_abi::errno::ENOSYS;

use crate::fs::KResult;
use crate::proc::Process;

/// Ağ sistem çağrıları.
pub fn syscall(_p: &Arc<Process>, _n: usize, _a: [usize; 6]) -> KResult<usize> {
    Err(ENOSYS)
}
