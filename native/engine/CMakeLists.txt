# pf-host: Ping Floyd's native guitar engine (Windows: ASIO, else WASAPI; macOS: CoreAudio). JUCE 9 for devices and VST3/AU
# hosting with editor windows. Licence: AGPLv3, using JUCE's AGPLv3 option (see ../LICENSE.md).
#   npm run native:build   (Windows: build.cmd, macOS: build.sh), or: cmake -B build/out -G Ninja -DCMAKE_BUILD_TYPE=Release && cmake --build build/out
cmake_minimum_required(VERSION 3.22)
# macOS: one universal binary for both dmgs; Electron 45 needs macOS 12 anyway
set(CMAKE_OSX_ARCHITECTURES "arm64;x86_64" CACHE STRING "")
set(CMAKE_OSX_DEPLOYMENT_TARGET 12.0 CACHE STRING "")
project(pf_host VERSION 0.2.0 LANGUAGES C CXX)
set(CMAKE_CXX_STANDARD 20)

include(FetchContent)
# A JUCE clone in build/juce (gitignored) is used as is, so a rebuild needs no network.
if(EXISTS ${CMAKE_CURRENT_SOURCE_DIR}/build/juce/CMakeLists.txt)
  set(FETCHCONTENT_SOURCE_DIR_JUCE ${CMAKE_CURRENT_SOURCE_DIR}/build/juce)
endif()
FetchContent_Declare(juce GIT_REPOSITORY https://github.com/juce-framework/JUCE.git GIT_TAG 9.0.7 GIT_SHALLOW ON)
FetchContent_MakeAvailable(juce)

if(APPLE)
  # a plain executable, not an .app: it lives in Ping Floyd.app/Contents/Resources (signed with the app); still a GUI
  # (JUCEApplication, editor windows), running as an accessory without a Dock icon (pf-host.cpp)
  juce_add_console_app(pf-host PRODUCT_NAME "pf-host")
else()
  juce_add_gui_app(pf-host PRODUCT_NAME "pf-host")
endif()
juce_generate_juce_header(pf-host)
target_sources(pf-host PRIVATE pf-host.cpp $<$<PLATFORM_ID:Darwin>:pf-mac.cpp> $<$<PLATFORM_ID:Windows>:pf-win.cpp>) # pf-mac.cpp: CoreAudio's latency reads; pf-win.cpp: power throttling
target_compile_definitions(pf-host PRIVATE
  JUCE_PLUGINHOST_VST3=1 JUCE_PLUGINHOST_AU=1 JUCE_ASIO=1 JUCE_WASAPI=1 $<$<PLATFORM_ID:Linux>:JUCE_JACK=1>
  JUCE_WEB_BROWSER=0 JUCE_USE_CURL=0
  JUCE_APPLICATION_NAME_STRING="pf-host")
target_link_libraries(pf-host PRIVATE juce::juce_audio_utils juce::juce_audio_processors juce::juce_dsp # juce_dsp: the built-in effects (pf-fx.h)
  PUBLIC juce::juce_recommended_config_flags juce::juce_recommended_warning_flags)
# Link-time optimization as JUCE's juce_recommended_lto_flags, but incremental: its full LTO spent ~90% of a rebuild
# re-optimizing all of JUCE in the link (CI: 145 s of 155 on Windows, 125 s of 140 for both mac arches). MSVC keeps
# the last link's state (pf-host.iobj) and redoes only what changed; clang's ThinLTO runs in parallel and caches each
# module's code (build/out/lto-cache).
if(MSVC)
  target_compile_options(pf-host PRIVATE $<$<CONFIG:Release>:/GL>)
  target_link_options(pf-host PRIVATE $<$<CONFIG:Release>:/LTCG:INCREMENTAL>)
elseif(APPLE)
  target_compile_options(pf-host PRIVATE $<$<CONFIG:Release>:-flto=thin>)
  # -weak_reference_mismatches: JUCE's workaround for an Xcode 15 linker bug, kept
  target_link_options(pf-host PRIVATE $<$<CONFIG:Release>:-flto=thin LINKER:-cache_path_lto,${CMAKE_BINARY_DIR}/lto-cache
    LINKER:-weak_reference_mismatches,weak>)
else()
  target_link_libraries(pf-host PUBLIC juce::juce_recommended_lto_flags)
endif()
