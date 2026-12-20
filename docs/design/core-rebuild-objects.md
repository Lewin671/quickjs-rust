# Core rebuild: keys, shapes, slots and ICs

Target contract for [core rebuild](core-rebuild.md); S1 ordinary storage, S2 named stores/caches. Paths below are under `crates/qjs-runtime/src/`.

## Keys and lifetime

Extend `property/atom.rs::AtomDomain`, not a parallel interner. One runtime group
owns the domain; communicating realms share it. `KeyId(NonZeroU32)` is 4 bytes,
recycled only after the last lease dies. Strings intern exact UTF-16; symbols
intern identity in the same namespace. Private names remain separate internal identities.
`KeyRecord` contains kind, text or strong symbol handle, cached canonical array
index and a domain identity. It never folds `"01"` into `"1"`.

`KeyLease(Rc<KeyRecord>)` is an 8-byte owner. Shapes, dictionaries and linked code
retain leases; an operation's borrowed ID is valid while its lease/domain live.
The domain's string/symbol content indices are weak and swept with the live-size
rule. The ID directory exists only in tests; production sweep sizing uses the
content indices. Symbol identities use the engine's NameHasher. Numeric IDs alone must not pin every historically interned key.
Escaping objects retain the domain through their layouts. Shape roots live on
runtime/realm owners outside the domain: no domain→root→shape→domain RC cycle.
A free list recycles dead IDs before minting new ones. Bare IDs never outlive their borrowed leases; live shapes, dictionaries,
linked code and lease-owning caches prevent reuse. Layout identities/versions
remain non-reused. Production u32 exhaustion requires more than 2^32 live key
records and follows allocation-failure abort, not a JS exception; an internal
try_intern supports test-only capped domains (lead decision 2026-10-30). Foreign
compiled names relink once by units; existing cross-realm values share the original domain. A foreign
domain cannot validate an IC by integer equality; host ingress must normalize
keys or report an explicit domain error, never reinterpret IDs.

`to_key(&mut Context, Value) -> Result<KeyLease>` performs observable ToPrimitive
once, then interns; named bytecode operands use prelinked leases. Host `&str`
entry points convert once; internal slot access never formats or hashes text.
Compact/typed static-name misses use domain-checked weak lease links; dead keys
remain recyclable. Computed JsString keys memoize one live lease in metadata;
reads never intern, and mutation/COW clears the memo. The production string-value
header is 72 bytes: the matcher mode occupies scalar padding and the cached
slice/key lease share a 24-byte payload, with no extra allocation. No receiver/domain is pinned.

## Physical layout (S2 assertions)

| Type | Fields / size |
| --- | --- |
| `ShapeEntry` | `key:u32, slot:u32, order:u32, attrs:u16, reserved:u16` = 16 bytes |
| `NamedStore` | `layout:Rc<Layout>` 8, `values:ValueSlots` 32, cold metadata pointer 8, inline strong prototype edge 16 = 64 bytes; `RefCell` wrapper 72; dictionary epoch resides in its private Layout |
| Ordinary hot payload | `named:RefCell<NamedStore>` 72, tagged cold pointer 16, index count 4, packed flags/edit count/padding 4 = 96 bytes, excluding RC header |
| Array hot/cold payload | 56-byte header: dense Vec RefCell 32, packed length/flags 8, scoped seed owner 8, cold pointer 8. Optional hole payload 40: holes RefCell 32 and lazy named pointer 8; a separate NamedStore RefCell 72 is created only on named/prototype mutation. Realm shares the default empty seed; probes allocate nothing. |
| `Slot` | One owning `Value`: initially 16 bytes, S5 target 8; TDZ/hole state separate from ordinary data |
| `Layout` | 80-byte prototype-bound header carrying monotonic never-reused `LayoutId(NonZeroU64)` (replacing the weak owner back-pointer); shared leased property buffer; parent/root/transition links cold. Buffers through two keys are interned independently of prototypes; shared buffers through four keys use linear lookup, then one ID index. |
| `Dictionary` | Private identity + `u64` structural version; key-ID index, attributes/order and slot allocation are its sole authority |

Compile-time assertions verify these sizes on aarch64/x86_64 macOS; a layout
estimate alone is no ABI proof. Values remain keyless: zero/one/two slots are inline; larger stores use one
heap vector. Direct pair literals allocate no temporary slot buffer.
Slot storage may pool capacity, never keys. Accessor slots hold `undefined` in
the value vector and their getter/setter pair in the cold slot-indexed table;
the shape decides descriptor kind. Bulk descriptor APIs construct `Property`
only on demand. Symbol descriptors join this authority, not a second cold table. Nonempty host
ObjectRef construction requires an ordered vector; legacy HashMap constructor
entry points accept only empty input, keeping S2 empty creation sites compatible.

The [shape contract](core-rebuild-shapes.md) owns transitions, metadata retention, dictionary edits and integrity transitions.

## Shared semantic API

Builtins call `get(ctx, receiver, key)`, `set(ctx, base, key, value, receiver,
strict)`, `get_own_descriptor`, `define_own`, `delete_own`, `own_keys` and
`set_prototype`. The internal own-slot API returns a scoped `Data/Accessor/Miss/
Exotic` result; a data hit loads the current value once. Release every storage
borrow before getter, setter, Proxy trap, coercion, callback or lazy installation.
Set proves writable own data and the actual receiver; inherited setter, super,
Reflect.set, additions and strict errors retain their complete algorithms.

Arrays, functions, wrappers, Map/Set and ordinary objects embed the same NamedStore.
Dense/sparse indices, array length and mapped arguments stay exotic; typed-array
canonical numeric indices and detachment use their own algorithms. String virtual
indices, function lazy name/length/prototype, namespace live exports and private
slots retain semantic hooks. StringData and DateValue use small typed payloads with lazy stable general extensions, never named keys. Boxed String length is ordinary readonly data; indices keep their hooks. An intrinsic realm template constructs the final String layout with live per-object text/length. Hooks materialize into the same store when required.
S1's intrinsic Array.prototype is an ObjectRef: its length/index definitions run
array validation/shrink hooks before NamedStore; ordinary creation and slot-write
caches decline that receiver.
No symbol/text property table survives outside it. Prototype slots retain live
array/function/Map/Set identity (`value/object.rs::Prototype`), never copied descriptors. Named values and owning prototype edges participate in iterative object/array/function teardown.

## Inline caches

One cache per named site, mono first, bounded four-way poly then megamorphic lookup.
Only guards/hits inline into dispatch; miss, update, poly/mega and verification
functions are cold and never inlined. Own-data guard: domain + kind + shape ID (dictionary ID/version)
+ descriptor bits + slot. It does not guard the property's value or receiver
address. Entries hold weak layout tokens, never a strong receiver. Own-data hits always load live; inherited data/accessors may cache cell-protected constants with weak RC payloads.
The first mono entry is immutable after publication; its hot guard reads no
mutable IC metadata. Replacement disables it before using cold mono/four-way
state. One inactive weak token may remain until site destruction, with no fifth
active way or owning value/receiver pin. Clear/reuse never reactivates that token.
Shared bytecode handles are 8 bytes; loop-owned sites embed the same 96-byte data in their program vector. The implemented entry is 32 bytes: weak layout/version 16, slot 4, kind and padding 4, optional cold chain pointer
8; four-way storage is allocated only when a second guard is admitted. A fifth independent live guard makes the site permanently megamorphic. Monomorphic and 4-way `SharedOwnPoly` ordinary-object hits match monotonic `LayoutId` plus live `AtomDomain` identity and copy directly into `&mut regs[dst]` without closure indirection or `Option<Value>` `sret` copies (`CacheData <= 112` bytes, `Entry == 32` bytes). Megamorphic ordinary-object reads consult a lazily allocated, bounded 4,096-entry `MegaTable` on `AtomDomain` in-segment, keyed strictly by `(LayoutId, epoch, KeyId[, key_recycle_gen])` (never raw `Rc` addresses) and admitting only own data, cell-protected missing, weak-constant inherited data, and weak-layout append transitions (never accessors, virtuals, exotics, Proxies, or untrackable chains). An append transition shares the missing kind with reads, so it is admitted only when the key is proven absent from the whole prototype chain under the same structural dependency as a missing entry. Latin-1 property keys (`0x00..=0xFF`) probe `AtomDomain`'s `Box<[u8]>` table directly without UTF-8 validation.
Typed numeric stores guard the same own writable slot and update numeric
payloads directly, with normal replacement/drop when the old type differs.
Array prototype identity checks borrow the edge without cloning an owner.
Constructor prototype links use the same weak layout/version and live own-slot
read. Lazy/accessor misses retain full Get; virtual properties never become constants.
A cold store-add plan uses the prefix/prototype guards described in the
[shape contract](core-rebuild-shapes.md). Typed-loop stores explicitly exclude
additions, preserving their invariant-read hoisting proof.

Layouts include prototype identity and semantic hook flavor. Shared guards compare
weak allocation identity only; dictionary guards additionally compare versions.
A receiver owns its explicit prototype edge; layouts retain weak identities so
retained shapes cannot pin JavaScript values or realms. Roots and transition
trees are canonical per prototype/flavor. Root lookup is weak; the bounded
metadata cache retains reusable roots while their prototype lives. Geometrically
spaced sweeps on root misses evict dead-prototype metadata, bounding empty-binding
churn without losing reuse. Prototype mutation re-roots the layout. Unconditional array/string length hooks
precede IC lookup. The interpreter may evaluate a cell-proven native typed-array
length getter directly; custom accessors retain the ordinary call path.

Prototype holders keep shared shapes; roots and per-object validity metadata
are demand-driven. The [prototype contract](core-rebuild-prototypes.md) owns
edge lifetime, invalidation, weak constants and the value-instability policy.

S2 deletes the old unguarded exact-value/receiver variants and repeated probe
paths. In debug mode compare every IC result with
uncached semantic lookup without replaying accessors; disable ICs entirely for
a full correctness run. Count hits/misses by receiver family, hashing, transitions,
key interning, allocations and bounded retained nodes; do not claim a 90% hit
rate independent of the operations/programs measured.

## S2 semantic ports and verification

Arrays share a realm-owned empty authority and explicit prototype; mutation
forks the same NamedStore into cold storage. Array headers are 56 bytes, cold
holes data 40 with a separate lazy 72-byte named payload; functions embed a 32-byte lazy authority and have
304-byte headers, excluding RC headers. Named probes allocate no array cold data.
Original lazy property order is reserved before later keys. Function virtual
state is part of layout flavor; hooks publish into the authority when observed.
Every production constructor receives the realm/prototype explicitly. Realm
intrinsics are stable creation inputs even when bindings are overwritten; an
AtomDomain can serve several realms and is never an intrinsic identity.

`value/named.rs` is the borrowed receiver facade for all cache consumers.
Interpreter, compact/wide, typed loops and leaf readers share one shape IC;
Proxy, namespace live exports and unmodeled exotic keys use their semantic hooks.
`QJS_DISABLE_IC=1` disables named/enumeration IC admission and hits.
`QJS_VERIFY_IC=1` in debug builds compares hits with complete pure uncached outcomes,
without replaying accessors, key coercion or Proxy traps. These modes are captured
once per AtomDomain/runtime group. Creation-miss proofs share prototype generations and prototype-sensitive roots; IC-off disables these and global-object slot memos. Perf counters partition IC hits/misses, generic own probes and
text-index linking queries by receiver family; they compile out of production timing builds.
