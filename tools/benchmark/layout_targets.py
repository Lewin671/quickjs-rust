"""Semantic engine roles shared by layout selection and audit."""
from typing import Mapping

# The engine crate as it appears in a decoded symbol; `audit` uses it to tell
# order-file entries naming this engine from standard-library ones.
RUNTIME_CRATE = "qjs_runtime"

_BYTECODE = f"{RUNTIME_CRATE}::bytecode"
_VM_MOD = f"{_BYTECODE}::vm"
_DISPATCH = f"{_VM_MOD}::dispatch"
_EXEC_CTX = f"{_VM_MOD}::unchecked::exec_frame::ExecCtx"
_INLINE_PROPS = f"{_VM_MOD}::inline_props"
_INLINE_MATH = f"{_VM_MOD}::inline_math"
_INLINE_GLOBAL = f"{_VM_MOD}::inline_data::global"
_VM = f"{_VM_MOD}::Vm"

# The unified register VM's fast-mode (`SLOW = false`) dispatch loop, as a
# canonical name. The concrete non-generic entry `run_frame_dispatch_fast` is
# preferred; `run_frame_dispatch::<b0_>` remains as a fallback so historical
# binaries audit cleanly.
FAST_EXECUTOR = f"{_DISPATCH}::run_frame_dispatch_fast"
FAST_EXECUTOR_FALLBACK = f"{_DISPATCH}::run_frame_dispatch::<b0_>"
# The slow-mode (`SLOW = true`) dispatch loop, pinned separately from the fast
# executor so slow-mode code does not share hot fetch/cache lines with fast mode.
SLOW_EXECUTOR = f"{_DISPATCH}::run_frame_dispatch_slow"
SLOW_EXECUTOR_FALLBACK = f"{_DISPATCH}::run_frame_dispatch::<b1_>"

# Compatibility aliases for callers importing the historical constant names.
WIDE_EXECUTOR = FAST_EXECUTOR
WIDE_EXECUTOR_FALLBACK = FAST_EXECUTOR_FALLBACK
INTERPRETER_EXECUTOR = SLOW_EXECUTOR
INTERPRETER_EXECUTOR_FALLBACK = SLOW_EXECUTOR_FALLBACK

# The executor's hot out-of-line callees, in their pinned order. Each owns a
# fixed-size slot so that a callee growing does not move the ones after it.
# Only single-body symbols belong here (e.g. `try_fast_set_prop::<b0_>` emits
# a closure body at a second address and is intentionally omitted).
CALLEES = (
    f"<{_VM}>::dispatch_fast",
    f"<{_EXEC_CTX}>::try_fast_call_local",
    f"<{_EXEC_CTX}>::try_fast_call_global",
    f"<{_EXEC_CTX}>::try_fast_call_plain",
    f"<{_EXEC_CTX}>::try_fast_call_resolved_ool",
    f"<{_EXEC_CTX}>::try_fast_return",
    f"<{_EXEC_CTX}>::try_fast_call_local_contiguous",
    f"<{_EXEC_CTX}>::try_fast_call_global_contiguous",
    f"<{_EXEC_CTX}>::try_fast_native_local_in_frame",
    f"<{_VM}>::try_fast_return_to_caller",
    f"{_INLINE_PROPS}::try_fast_get_index::<b0_>",
    f"{_INLINE_PROPS}::try_fast_set_index",
    f"{_INLINE_PROPS}::try_fast_set_named::<b0_>",
    f"{_INLINE_PROPS}::try_fast_get_prop::<b0_>",
    f"{_INLINE_PROPS}::try_fast_get_named_same_reg",
    f"{_INLINE_PROPS}::try_fast_get_method_named",
    f"{_INLINE_PROPS}::try_fast_get_this_method_named",
    f"{_INLINE_MATH}::try_fused_global_math_in_regs",
    f"{_DISPATCH}::try_guarded_math_in_regs",
    f"{_INLINE_GLOBAL}::try_fast_global_op_promoted",
    f"{_INLINE_GLOBAL}::try_fast_global_op_unpromoted",
    f"{_INLINE_GLOBAL}::try_fast_load_global_unpromoted",
    f"<{RUNTIME_CRATE}::value::array::ArrayRef>::direct_dense_index_value",
    f"<{RUNTIME_CRATE}::value::object::ObjectRef>::own_data_property_read",
    f"<{RUNTIME_CRATE}::value::object::ObjectRef>::write_existing_own_data_property",
    f"<{_VM}>::dispatch_slow",
)
# Per-callee page offsets, if a specific callee ever requires an explicit offset.
CALLEE_OFFSETS: Mapping[str, int] = {}

# When the linker emits more than one body of a pinned function -- a duplicate
# it suffixed, or a second `{closure}` -- no symbol table says which body a
# caller reaches, so nothing here picks one: the target is reported as
# ambiguous and left out of the head. Name the exact spelling to pin here when
# one of them is the body that runs, which is a decision only a measurement
# can make. Empty by default, so the ambiguity is always reported instead of
# resolved by a guess.
SELECTED_SPELLINGS: Mapping[str, str] = {}

# Slow-mode callees placed in the `.qjs_hot.9xx_*` tail after `SLOW_EXECUTOR`.
SLOW_SECTION_CALLEES = (f"<{_VM}>::dispatch_slow",)

# After the budgeted callees: defined once per codegen unit, in a number of
# copies that changes with unrelated code, so nothing pinned may follow them.
TAIL_CALLEES = (
    f"<{RUNTIME_CRATE}::value::Value as core::clone::Clone>::clone",
    f"core::ptr::drop_in_place::<{RUNTIME_CRATE}::value::Value>",
)

# One role per row of the head. Each executor role accepts an alternative
# spelling of the same loop (preferred one first); every callee and tail
# callee is a slot of its own.
EXECUTOR_ROLES = ("fast executor", "slow executor")
ROLE_TARGETS = (
    ("fast executor", (FAST_EXECUTOR, FAST_EXECUTOR_FALLBACK)),
    ("slow executor", (SLOW_EXECUTOR, SLOW_EXECUTOR_FALLBACK)),
    *((("callee"), (name,)) for name in CALLEES),
    *((("tail callee"), (name,)) for name in TAIL_CALLEES),
)
ROLE_ORDER = EXECUTOR_ROLES + ("callee", "tail callee")
