@echo off
rem Runs MashCord with its data beside this file. Security software can deny an unsigned build any
rem write inside the user profile (ERROR_ACCESS_DENIED), and then the cache, saved logins and the
rem diagnostic log all stay read-only. Put this file next to mashcord.exe and start MashCord with it.
setlocal
set "ROOT=%~dp0"
if not exist "%ROOT%mashcord.exe" (
	echo Put this file next to mashcord.exe.
	exit /b 1
)
if not exist "%ROOT%data" (
	mkdir "%ROOT%data" || exit /b 1
)
set "MASHCORD_DATA_DIR=%ROOT%data"
start "" "%ROOT%mashcord.exe" %*
endlocal
