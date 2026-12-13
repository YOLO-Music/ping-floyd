@echo off
rem Builds pf-host on Windows: needs VS 2022 Build Tools (C++), CMake and Ninja. JUCE is fetched by CMake.
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
set "PATH=C:\Program Files\CMake\bin;%LOCALAPPDATA%\Microsoft\WinGet\Links;%PATH%"
cd /d "%~dp0"
cmake -B build/out -G Ninja -DCMAKE_BUILD_TYPE=Release %* || exit /b 1
cmake --build build/out || exit /b 1
