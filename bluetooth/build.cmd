@echo off
set FW=%WINDIR%\Microsoft.NET\Framework64\v4.0.30319
set MD=%WINDIR%\System32\WinMetadata
"%FW%\csc.exe" /nologo /optimize /out:"%~dp0BleMidi.exe" /r:"%MD%\Windows.Devices.winmd" /r:"%MD%\Windows.Foundation.winmd" /r:"%MD%\Windows.Storage.winmd" /r:"%FW%\System.Runtime.dll" /r:"%FW%\System.Runtime.WindowsRuntime.dll" /r:"%FW%\System.Runtime.InteropServices.WindowsRuntime.dll" "%~dp0BleMidi.cs" "%~dp0HciTap.cs"
