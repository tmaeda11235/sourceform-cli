@echo off
setlocal
rem Run in x64 Native Tools Command Prompt with unpacked Microsoft.ML.OnnxRuntime.
if "%~1"=="" exit /b 2
set "sdk=%~f1"
pushd "%sdk%\runtimes\win-x64\native" || exit /b 1
cl.exe /nologo /LD /MD /EHsc /std:c++17 /O2 /I"%sdk%\build\native\include" "%~dp0ort_probe.cpp" onnxruntime.lib /link /OUT:daw_probe.dll
set "result=%errorlevel%"
popd
exit /b %result%
