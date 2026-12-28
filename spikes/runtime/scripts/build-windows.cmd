@echo off
rem usage: build-windows.cmd cpu^|vulkan^|cuda
rem Builds with Ninja: the Visual Studio generator compiles the ~200 .cu files
rem of ggml-cuda one at a time. SPIKE_DATA is the working folder outside the repo.
setlocal
if "%SPIKE_DATA%"=="" (echo set SPIKE_DATA first & exit /b 2)
if "%VULKAN_SDK%"=="" set "VULKAN_SDK=C:\VulkanSDK\1.4.350.0"
rem Pinned here because an older toolkit found first in PATH gets mixed in.
set "CUDA_PATH=%ProgramFiles%\NVIDIA GPU Computing Toolkit\CUDA\v12.9"
set "CUDAToolkit_ROOT=%CUDA_PATH%"
set "VSROOT=%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools"
call "%VSROOT%\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
set "VSCMAKE=%VSROOT%\Common7\IDE\CommonExtensions\Microsoft\CMake"
set "PATH=%CUDA_PATH%\bin;%VSCMAKE%\CMake\bin;%VSCMAKE%\Ninja;%PATH%"
set "CMAKE_GENERATOR=Ninja"
set "CARGO_TARGET_DIR=%SPIKE_DATA%\target-%1"
set FEATURES=
if not "%1"=="cpu" set FEATURES=--features %1
cd /d "%~dp0.."
cargo build --release --locked %FEATURES%
