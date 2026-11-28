@echo off
rem Build the D1.2 StorPort NVMe/TCP miniport with an x64 WDK.
rem Usage: build_d2.cmd [--unsigned] [--optimized] [--rdma-sim | --rdma-native]
rem By default this reproduces the old unoptimized, locally signed build.
rem ND_VS_DIR, ND_WDK_ROOT, ND_SDK_ROOT, ND_WDK_VERSION and ND_D2_OUT can override paths.
rem Set ND_SDK_ROOT separately when the kernel kit came from NuGet.
setlocal
set "BUILD_OPT=/Od"
set "SIGN_DRIVER=1"
set "DRIVER_NAME=nvmeofnd2"
set "TRANSPORT_DEFINE="
set "TRANSPORT_OBJ="
set "MINIPORT_SRC=%~dp0nvmeofnd.c"

:parse
if "%~1"=="" goto init
if /I "%~1"=="--ndk-provider-test" (
    if defined TRANSPORT_DEFINE exit /b 1
    set "DRIVER_NAME=nvmeofndkqa"
    set "TRANSPORT_DEFINE=/DNVMEOFND_RDMA_NATIVE /DNVMEOFND_NDK_QA"
    set "MINIPORT_SRC=%~dp0..\..\tests\ndk\miniport.c"
    shift /1
    goto parse
)
if /I "%~1"=="--rdma-native" (
    if defined TRANSPORT_DEFINE exit /b 1
    set "DRIVER_NAME=nvmeofrdma"
    set "TRANSPORT_DEFINE=/DNVMEOFND_RDMA_NATIVE"
    shift /1
    goto parse
)
if /I "%~1"=="--rdma-sim" (
    if defined TRANSPORT_DEFINE exit /b 1
    set "DRIVER_NAME=nvmeofrdsim"
    set "TRANSPORT_DEFINE=/DNVMEOFND_RDMA_SIM"
    shift /1
    goto parse
)
if /I "%~1"=="--unsigned" (
    set "SIGN_DRIVER=0"
    shift /1
    goto parse
)
if /I "%~1"=="--optimized" (
    set "BUILD_OPT=/O2"
    shift /1
    goto parse
)
echo Unknown option: "%~1"
exit /b 1

:init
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
if errorlevel 1 exit /b 1

if not defined ND_WDK_ROOT set "ND_WDK_ROOT=%ProgramFiles(x86)%\Windows Kits\10"
if not defined ND_SDK_ROOT set "ND_SDK_ROOT=%ND_WDK_ROOT%"
if not defined ND_WDK_VERSION set "ND_WDK_VERSION=10.0.26100.0"
set "WDKINC=%ND_WDK_ROOT%\Include\%ND_WDK_VERSION%"
set "WDKLIB=%ND_WDK_ROOT%\Lib\%ND_WDK_VERSION%"
set "SDKSHARED=%ND_SDK_ROOT%\Include\%ND_WDK_VERSION%\shared"
if not exist "%WDKINC%\km\storport.h" (
    echo WDK kernel headers missing at "%WDKINC%\km".
    exit /b 1
)
if not exist "%WDKLIB%\km\x64\storport.lib" (
    echo WDK x64 kernel libraries missing at "%WDKLIB%\km\x64".
    exit /b 1
)
if not exist "%SDKSHARED%\ntdef.h" (
    echo Windows SDK shared headers missing at "%SDKSHARED%".
    exit /b 1
)
set "SRC=%~dp0"
set "OUT=%ND_D2_OUT%"
if not defined OUT if "%DRIVER_NAME%"=="nvmeofndkqa" set "OUT=%SRC%sym\ndkqa"
if not defined OUT if "%DRIVER_NAME%"=="nvmeofrdma" set "OUT=%SRC%sym\rdma"
if not defined OUT if defined TRANSPORT_DEFINE set "OUT=%SRC%sym\rdsim"
if not defined OUT set "OUT=%SRC%sym\d2"
if not exist "%OUT%" mkdir "%OUT%"
if not exist "%OUT%" exit /b 1

set CFLAGS=/nologo /c /kernel /W4 /GS /guard:cf /GF /Gy /Oi /Zl %BUILD_OPT% /D_AMD64_ /DAMD64 /D_WIN64 /D_WIN32_WINNT=0x0A00 /D_WINVER=0x0A00 /DNTDDI_VERSION=0x0A00000C /DPOOL_NX_OPTIN=1 /DNDEBUG
set INCS=/I"%WDKINC%\km" /I"%WDKINC%\km\crt" /I"%SDKSHARED%"

echo Building x64 %DRIVER_NAME% with WDK %ND_WDK_VERSION%, %BUILD_OPT%
cl %CFLAGS% %TRANSPORT_DEFINE% %INCS% /Fo"%OUT%\nvmeofnd.obj" "%MINIPORT_SRC%"
if errorlevel 1 (echo CL FAILED nvmeofnd.c & exit /b 2)

if defined TRANSPORT_DEFINE goto link_driver
set TRANSPORT_OBJ="%OUT%\nvmeof_tcpk.obj"
rem Rename the WSK transport's stub DriverEntry when it is linked into the miniport.
cl %CFLAGS% %INCS% /DDriverEntry=NvtcpkLibraryEntry /Fo"%OUT%\nvmeof_tcpk.obj" "%SRC%nvmeof_tcpk.c"
if errorlevel 1 (echo CL FAILED nvmeof_tcpk.c & exit /b 3)


:link_driver
link /nologo /DRIVER:WDM /SUBSYSTEM:NATIVE,1.10 /MACHINE:X64 /GUARD:CF /OPT:REF /OPT:ICF /DEBUG /ENTRY:GsDriverEntry /LIBPATH:"%WDKLIB%\km\x64" /OUT:"%OUT%\%DRIVER_NAME%.sys" "%OUT%\nvmeofnd.obj" %TRANSPORT_OBJ% ntoskrnl.lib hal.lib wdm.lib storport.lib netio.lib BufferOverflowK.lib
if errorlevel 1 (echo LINK FAILED & exit /b 4)

if "%SIGN_DRIVER%"=="1" (
    "%ND_WDK_ROOT%\bin\%ND_WDK_VERSION%\x64\signtool.exe" sign /fd sha256 /s My /n "NVMeoF Test Driver" "%OUT%\%DRIVER_NAME%.sys"
    if errorlevel 1 (echo SIGN FAILED & exit /b 5)
) else (
    echo Unsigned build for compile verification.
)

dir "%OUT%\%DRIVER_NAME%.sys"
exit /b 0
