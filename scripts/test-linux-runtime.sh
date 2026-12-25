#!/bin/sh
# 在只有 EL8 运行库的镜像中从安装目录执行。禁止用宿主系统的动态库补齐依赖。
set -eu
test "$(getconf GNU_LIBC_VERSION)" = 'glibc 2.28'
arch=$(node -p 'process.arch')
test "$arch" = "$1"
file="node_modules/@chaitin/snapkit/native/snapkit-linux-$arch.node"
ldd -r "$file" > /tmp/snapkit-ldd.log 2>&1 || { cat /tmp/snapkit-ldd.log; exit 1; }
cat /tmp/snapkit-ldd.log
if grep -E 'not found|undefined symbol' /tmp/snapkit-ldd.log; then exit 1; fi
LD_BIND_NOW=1 node --input-type=module <<'JS'
import assert from 'node:assert/strict'
import {createRequire} from 'node:module'
import {snapkit, version} from '@chaitin/snapkit'
assert.equal(createRequire(import.meta.url)('@chaitin/snapkit').snapkit, snapkit)
assert.equal(typeof snapkit.capabilities().recording, 'boolean')
console.log('已加载实际原生模块', version, process.arch, process.report.getReport().header.glibcVersionRuntime)
JS
