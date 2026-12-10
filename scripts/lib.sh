#!/usr/bin/env bash
# Shared helpers for repository scripts. Source after defining ROOT_DIR:
#
#   ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
#   . "$ROOT_DIR/scripts/lib.sh"
#
# Helpers return non-zero instead of exiting so each caller keeps its own
# failure policy.

# Echoes the number of online CPUs, falling back to sysctl and then to 1.
# Used as the default parallelism for the Test262 runners.
qjs_detect_jobs() {
  local jobs=""
  if command -v getconf >/dev/null 2>&1; then
    jobs="$(getconf _NPROCESSORS_ONLN 2>/dev/null || true)"
  fi
  case "$jobs" in
    ''|*[!0-9]*|0)
      if command -v sysctl >/dev/null 2>&1; then
        jobs="$(sysctl -n hw.ncpu 2>/dev/null || true)"
      fi
      ;;
  esac
  case "$jobs" in
    ''|*[!0-9]*|0) jobs=1 ;;
  esac
  echo "$jobs"
}

# Echoes a usable cargo binary, honoring $CARGO and the rustup default
# install location. Returns 1 when no cargo is available.
qjs_resolve_cargo() {
  local cargo_bin="${CARGO:-cargo}"
  if command -v "$cargo_bin" >/dev/null 2>&1; then
    printf '%s\n' "$cargo_bin"
  elif [ -x "$HOME/.cargo/bin/cargo" ]; then
    printf '%s\n' "$HOME/.cargo/bin/cargo"
  else
    return 1
  fi
}

# Ensures RUN_WITH_TIMEOUT points at the executable timeout wrapper,
# defaulting to scripts/run-with-timeout.sh.
qjs_require_run_with_timeout() {
  RUN_WITH_TIMEOUT="${RUN_WITH_TIMEOUT:-$ROOT_DIR/scripts/run-with-timeout.sh}"
  if [ ! -x "$RUN_WITH_TIMEOUT" ]; then
    echo "error: missing executable $RUN_WITH_TIMEOUT" >&2
    return 1
  fi
}

# Builds the pinned QuickJS-NG reference when its qjs binary, or any extra
# build artifact passed as an argument, is missing.
qjs_ensure_quickjs_ng() {
  local ng_dir="$ROOT_DIR/third_party/quickjs-ng"
  if [ ! -d "$ng_dir" ]; then
    echo "error: missing $ng_dir; run ./scripts/bootstrap.sh first" >&2
    return 1
  fi
  local artifact missing=0
  for artifact in "$ng_dir/build/qjs" "$@"; do
    [ -x "$artifact" ] || missing=1
  done
  if [ "$missing" -eq 1 ]; then
    make -C "$ng_dir" all
  fi
}

# Echoes the qjs-cli binary path, honoring a prebuilt $QJS_CLI_BIN and
# otherwise building it with the given cargo binary. Set
# QJS_CLI_PROFILE=release for optimized Test262 or gap-discovery runs; the
# default stays debug so local check loops do not pay release build cost.
qjs_build_cli_bin() {
  local cargo_bin="$1"
  if [ -n "${QJS_CLI_BIN:-}" ]; then
    if [ ! -x "$QJS_CLI_BIN" ]; then
      echo "error: QJS_CLI_BIN is not executable: $QJS_CLI_BIN" >&2
      return 1
    fi
    printf '%s\n' "$QJS_CLI_BIN"
    return 0
  fi
  local profile="${QJS_CLI_PROFILE:-debug}"
  # QJS_AGENTS=1 builds the CLI with the Test262 `$262.agent` multi-agent harness
  # (OS threads, cross-thread SharedArrayBuffer, real Atomics.wait/notify).
  local features=()
  if [ -n "${QJS_AGENTS:-}" ]; then
    features=(--features agents)
  fi
  case "$profile" in
    debug)
      "$cargo_bin" build -q -p qjs-cli ${features[@]+"${features[@]}"} >&2
      ;;
    release)
      "$cargo_bin" build -q --release -p qjs-cli ${features[@]+"${features[@]}"} >&2
      ;;
    *)
      echo "error: QJS_CLI_PROFILE must be debug or release: $profile" >&2
      return 1
      ;;
  esac
  local target_dir
  target_dir="$("$cargo_bin" metadata --format-version=1 --no-deps \
    | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p' \
    | head -n 1)"
  target_dir="${target_dir:-$ROOT_DIR/target}"
  local bin="$target_dir/$profile/qjs"
  if [ ! -x "$bin" ]; then
    echo "error: built qjs-cli binary is missing or not executable: $bin" >&2
    return 1
  fi
  printf '%s\n' "$bin"
}

# Echoes a short, self-describing cache directory name derived from the exact
# `tools.benchmark.build_cache.RUST_RECIPE` (`cargo_args` + `environment`) that
# `qjs_build_revision` will invoke, so a recipe change can never collide with a
# stale cached executable.
qjs_recipe_cache_key() {
  local root="$1"
  (
    cd "$root" && PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$root" python3 -c '
import hashlib, json
from tools.benchmark.build_cache import RUST_RECIPE
payload = json.dumps(
    {"cargo_args": RUST_RECIPE["cargo_args"], "environment": RUST_RECIPE["environment"]},
    sort_keys=True,
    separators=(",", ":"),
).encode("utf-8")
print("recipe-" + hashlib.sha256(payload).hexdigest()[:12])
'
  )
}

# Builds qjs-cli (release) for one exact commit in a clean detached worktree
# and caches the executable under target/perf-loop/<recipe-key>/rev-<sha>/qjs;
# echoes its path. A clean worktree is what lets a build receipt state
# `dirty: false`. Usage:
#   bin="$(qjs_build_revision "$ROOT_DIR" "$cargo_bin" <sha>)"
qjs_build_revision() {
  local root="$1" cargo_bin="$2" sha="$3"
  local recipe_key
  recipe_key="$(qjs_recipe_cache_key "$root")" || return 1
  local cache="$root/target/perf-loop/$recipe_key"
  local bin="$cache/rev-$sha/qjs"
  if [ ! -x "$bin" ]; then
    local worktree
    worktree="$(mktemp -d "${TMPDIR:-/tmp}/qjs-rev-build.XXXXXX")" || return 1
    rmdir "$worktree"
    echo "building qjs at $sha" >&2
    git -C "$root" worktree add --detach --quiet "$worktree" "$sha" || return 1
    local built
    if ! built="$(cd "$root" && PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$root" python3 -m tools.benchmark.build_cache \
        build-rust --cargo "$cargo_bin" --source "$worktree" --target-dir "$cache/build-rev")"; then
      git -C "$root" worktree remove --force "$worktree"
      return 1
    fi
    mkdir -p "$(dirname "$bin")"
    cp "$built" "$bin.tmp" && mv "$bin.tmp" "$bin"
    git -C "$root" worktree remove --force "$worktree"
  fi
  printf '%s\n' "$bin"
}
