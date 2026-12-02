//! Stack borrows for effectful VM segments. No activation/realm clone or
//! binding container is created around a native/coercion/property operation.
use super::frame_bank::{PREFIX, ROOT_FULL_ENV};
use super::vm::Vm;
use crate::context::{ActivationBorrow, CallSeed, Context};

impl Vm<'_, '_> {
    #[inline]
    pub(super) fn context(&mut self) -> Context<'_> {
        let top = self.storage.frames.len() - 1;
        let header = &mut self.storage.frames[top];
        if top == 0 && (header.flags & ROOT_FULL_ENV) != 0 {
            return Context {
                runtime: self.runtime,
                activation: ActivationBorrow::Full(
                    self.root_env.as_mut().expect("root activation"),
                ),
                native: None,
            };
        }
        if header.service.owner.get().is_some() {
            return Context {
                runtime: self.runtime,
                activation: ActivationBorrow::Full(
                    header.service.owner.get_mut().expect("owner present"),
                ),
                native: None,
            };
        }
        let base = header.service.base as usize;
        let prefix = &self.storage.registers[base - PREFIX..base];
        let crate::Value::Function(function) = &prefix[0] else {
            unreachable!("indexed frame must carry callee function");
        };
        Context {
            runtime: self.runtime,
            activation: ActivationBorrow::Indexed {
                state: &mut header.service,
                seed: CallSeed {
                    function,
                    prefix: prefix.try_into().expect("four call-prefix slots"),
                },
            },
            native: None,
        }
    }
}
