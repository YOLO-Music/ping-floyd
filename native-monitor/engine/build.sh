#!/bin/sh
# Builds pf-host on macOS (a universal arm64 + x86_64 binary): needs the Xcode command line tools, CMake and Ninja
# (brew install cmake ninja). JUCE is fetched by CMake.
set -e
cd "$(dirname "$0")"
cmake -B build/out -G Ninja -DCMAKE_BUILD_TYPE=Release "$@"
cmake --build build/out
