//! Production liquid value/runtime modules exposed to the standalone persistence integration
//! test. The application LiquidPlugin is deliberately not registered in this test crate.

#[path = "../../src/liquid/block_fluid.rs"]
pub(crate) mod block_fluid;
#[path = "../../src/liquid/runtime.rs"]
pub(crate) mod runtime;
#[path = "../../src/liquid/wake.rs"]
pub(crate) mod wake;

pub(crate) use block_fluid::*;
pub(crate) use runtime::*;
pub(crate) use wake::*;
