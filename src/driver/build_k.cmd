@echo off
rem build_k.cmd - build nvmeofk_lb.sys (the D3 listener + same-card loopback test driver).
rem Same shape as build_d2.cmd: cl /kernel /guard:cf + link /DRIVER /GUARD:CF.
rem ND_VS_DIR, ND_WDK_ROOT, ND_WDK_VERSION and ND_K_OUT can override paths.
setlocal
if not defined ND_VS_DIR (
    set "VSLOCATOR=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
)
if not defined ND_VS_DIR if exist "%VSLOCATOR%" (
    for /f "usebackq delims=" %%P in (`"%VSLOCATOR%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "ND_VS_DIR=%%P"
)
if not defined ND_VS_DIR set "ND_VS_DIR=F:\Microsoft Visual Studio\18\Community"
if not exist "%ND_VS_DIR%\VC\Auxiliary\Build\vcvarsall.bat" (
    echo No x64 MSVC installation found. Set ND_VS_DIR to the Visual Studio directory.
    exit /b 1
)
call "%ND_VS_DIR%\VC\Auxiliary\Build\vcvarsall.bat" x64 >nul
if errorlevel 1 (echo VCVARS FAILED & exit /b 1)

if not defined ND_WDK_ROOT set "ND_WDK_ROOT=%ProgramFiles(x86)%\Windows Kits\10"
if not defined ND_WDK_VERSION set "ND_WDK_VERSION=10.0.26100.0"
if not defined ND_SDK_ROOT set "ND_SDK_ROOT=%ND_WDK_ROOT%"
set "SDKSHARED=%ND_SDK_ROOT%\Include\%ND_WDK_VERSION%\shared"
set "WDKINC=%ND_WDK_ROOT%\Include\%ND_WDK_VERSION%"
set "WDKLIB=%ND_WDK_ROOT%\Lib\%ND_WDK_VERSION%"
if not exist "%WDKINC%\km\ndkpi.h" (
    echo NDK kernel headers missing at "%WDKINC%\km".
    exit /b 1
)
if not exist "%WDKLIB%\km\x64\netio.lib" (
    echo WDK x64 kernel libraries missing at "%WDKLIB%\km\x64".
    exit /b 1
)
set "SRC=%~dp0"
if "%~1"=="" (set "NAME=nvmeofk_lb") else (set "NAME=%~1")
set "OUT=%ND_K_OUT%"
if not defined OUT set "OUT=%SRC%sym\k"
if not exist "%OUT%" mkdir "%OUT%"
if not exist "%OUT%" exit /b 1

set CFLAGS=/nologo /c /kernel /W4 /GS /guard:cf /GF /Gy /Zl /D_AMD64_ /DAMD64 /D_WIN64 /D_WIN32_WINNT=0x0A00 /D_WINVER=0x0A00 /DNTDDI_VERSION=0x0A00000C /DPOOL_NX_OPTIN=1 /DNDEBUG
set INCS=/I"%WDKINC%\km" /I"%WDKINC%\km\crt" /I"%SDKSHARED%"

echo === compiling nvmeofk.c ===
cl %CFLAGS% %INCS% /Fo"%OUT%\nvmeofk.obj" "%SRC%nvmeofk.c"
if errorlevel 1 (echo CL FAILED nvmeofk.c & exit /b 2)

echo === linking ===
link /nologo /DRIVER /SUBSYSTEM:NATIVE,1.10 /MACHINE:X64 /GUARD:CF /OPT:REF /OPT:ICF /DEBUG /ENTRY:GsDriverEntry /LIBPATH:"%WDKLIB%\km\x64" /OUT:"%OUT%\%NAME%.sys" "%OUT%\nvmeofk.obj" ntoskrnl.lib hal.lib wdm.lib netio.lib BufferOverflowK.lib
if errorlevel 1 (echo LINK FAILED & exit /b 4)

echo === result ===
dir "%OUT%\%NAME%.sys"
exit /b 0

