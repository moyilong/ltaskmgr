#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

if [[ $(uname -s) != Linux ]]; then
    echo '请在 Linux 上运行此脚本。' >&2
    exit 1
fi

case $(uname -m) in
    x86_64) target=x86_64-unknown-linux-musl ;;
    aarch64|arm64) target=aarch64-unknown-linux-musl ;;
    *) echo "不支持的架构：$(uname -m)" >&2; exit 1 ;;
esac

if ! rustup target list --installed | grep -Fxq "$target"; then
    echo "缺少 Rust 目标：$target（可运行 rustup target add $target）" >&2
    exit 1
fi

if [[ -f /etc/alpine-release ]]; then
    compiler=cc
    # Alpine's system CRT and libgcc_s need its own linker during host builds.
    cargo_config=(--config "target.${target}.linker=\"gcc\"" --config "target.${target}.rustflags=[]")
else
    compiler=musl-gcc
    cargo_config=()
fi
if ! command -v "$compiler" >/dev/null 2>&1; then
    echo "缺少 C 编译器：$compiler；请先安装 musl C 工具链。" >&2
    exit 1
fi

compiler_var="CC_${target//-/_}"
export "$compiler_var=$compiler"
cargo "${cargo_config[@]}" build --locked --release --target "$target" --bin ltaskmgr

binary="target/$target/release/ltaskmgr"
if command -v readelf >/dev/null 2>&1; then
    if readelf --program-headers "$binary" | grep -q INTERP ||
       readelf --dynamic "$binary" 2>/dev/null | grep -q '(NEEDED)'; then
        echo '构建产物包含动态加载器或共享库依赖。' >&2
        exit 1
    fi
fi
echo "已生成：$binary"
