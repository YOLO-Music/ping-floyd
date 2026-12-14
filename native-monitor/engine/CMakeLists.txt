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
target_sources(pf-host PRIVATE pf-host.cpp)
target_compile_definitions(pf-host PRIVATE
  JUCE_PLUGINHOST_VST3=1 JUCE_PLUGINHOST_AU=1 JUCE_ASIO=1 JUCE_WASAPI=1 $<$<PLATFORM_ID:Linux>:JUCE_JACK=1>
  JUCE_WEB_BROWSER=0 JUCE_USE_CURL=0
  JUCE_APPLICATION_NAME_STRING="pf-host" JUCE_APPLICATION_VERSION_STRING="0.2.0")
target_link_libraries(pf-host PRIVATE juce::juce_audio_utils juce::juce_audio_processors juce::juce_dsp # juce_dsp: the built-in effects (pf-fx.h)
  PUBLIC juce::juce_recommended_config_flags juce::juce_recommended_lto_flags juce::juce_recommended_warning_flags)
