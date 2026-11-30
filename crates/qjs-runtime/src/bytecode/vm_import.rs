//! Dynamic `import()` evaluation and module-host threading for the VM.
//!
//! The realm's [`crate::module::ModuleHostRef`] rides on the VM so every
//! `crate::context::ActivationContext` it builds (frame envs, nested-call envs, the job-draining env)
//! keeps the host reachable; an `Op::ImportCall` then builds the import promise
//! through [`crate::promise::dynamic_import`], which schedules a host load job
//! that settles the promise as a microtask.

use crate::{ModuleResolver, RuntimeError, Value};

use super::ir::Bytecode;
use super::vm::Vm;

/// Evaluates compiled script bytecode with a dynamic-import host installed on
/// the script realm, draining the promise job queue (including any import jobs)
/// before returning the completion value.
pub(super) fn eval_bytecode_with_module_resolver(
    bytecode: &Bytecode,
    referrer: &str,
    resolver: Box<dyn ModuleResolver>,
) -> Result<Value, RuntimeError> {
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = Vm::new(bytecode, &mut runtime, activation)?;
    let host = crate::module::new_script_module_host(referrer, resolver, vm.realm.clone());
    vm.env.set_module_host(host.clone());
    vm.module_host = Some(host);
    let value = vm.run()?;
    vm.drain_promise_jobs()?;
    Ok(value)
}

/// Like [`eval_bytecode_with_module_resolver`], but installs a Test262
/// `$262.agent` context whose `AgentCanSuspend()` is `can_block`. Used by the
/// CLI's `--agent-cannot-block` mode so a `CanBlockIsFalse`-flagged case makes
/// `Atomics.wait` throw a `TypeError`.
#[cfg(feature = "agents")]
pub(super) fn eval_bytecode_with_module_resolver_in_agent(
    bytecode: &Bytecode,
    referrer: &str,
    resolver: Box<dyn ModuleResolver>,
    can_block: bool,
) -> Result<Value, RuntimeError> {
    let mut root = crate::context::HostRoot::script();
    if let Some(global) = root.activation.realm().global_this() {
        crate::global::install_test262_host(&mut root.context(), &global);
    }
    let (mut runtime, activation) = root.into_parts();
    let mut vm = Vm::new(bytecode, &mut runtime, activation)?;
    let host = crate::module::new_script_module_host(referrer, resolver, vm.realm.clone());
    vm.env.set_module_host(host.clone());
    vm.module_host = Some(host);
    vm.runtime.agent = Some(crate::agent::AgentContext::main(can_block));
    let value = vm.run()?;
    vm.drain_promise_jobs()?;
    Ok(value)
}

/// Evaluates a worker agent's script bytecode with `context` installed (its
/// shared cluster and broadcast inbox), draining the promise job queue. Runs on
/// the worker's own OS thread; it has no module host (worker sources do not use
/// dynamic `import()`).
#[cfg(feature = "agents")]
pub(super) fn eval_bytecode_in_agent_context(
    bytecode: &Bytecode,
    context: crate::agent::AgentContextRef,
) -> Result<Value, RuntimeError> {
    let mut root = crate::context::HostRoot::script();
    if let Some(global) = root.activation.realm().global_this() {
        crate::global::install_test262_host(&mut root.context(), &global);
    }
    let (mut runtime, activation) = root.into_parts();
    let mut vm = Vm::new(bytecode, &mut runtime, activation)?;
    vm.runtime.agent = Some(context);
    let value = vm.run()?;
    vm.drain_promise_jobs()?;
    Ok(value)
}

impl<'a, F: crate::bytecode::vm::VmFrame<'a>> Vm<'a, '_, F> {
    pub(super) fn import_call(
        &mut self,
        dst: u16,
        spec_reg: u16,
        opt_reg: u16,
        has_options: bool,
    ) -> Result<(), RuntimeError> {
        let options = if has_options {
            Some(self.take_reg(opt_reg))
        } else {
            None
        };
        let specifier = self.take_reg(spec_reg);
        let mut env = self.context();
        let promise = crate::promise::dynamic_import(specifier, options, &mut env);
        self.write_reg(dst, promise);
        Ok(())
    }
}
