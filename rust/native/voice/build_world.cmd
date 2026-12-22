@echo off
setlocal
rem Run in x64 Native Tools Command Prompt. Supply World/src and a new build folder.
if "%~2"=="" exit /b 2
set "src=%~f1"
if not exist "%src%\world\synthesis.h" exit /b 2
mkdir "%~f2" || exit /b 1
pushd "%~f2" || exit /b 1
cl.exe /nologo /LD /MD /EHsc /std:c++17 /O2 /I"%src%" "%~dp0world_probe.cpp" "%~dp0world_codec.cpp" "%src%\codec.cpp" "%src%\synthesis.cpp" "%src%\common.cpp" "%src%\fft.cpp" "%src%\matlabfunctions.cpp" /link /OUT:daw_world.dll
set "result=%errorlevel%"
popd
exit /b %result%
