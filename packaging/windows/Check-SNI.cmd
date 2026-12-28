@echo off
setlocal
set "REPORT=%TEMP%\spotifast-sni-check.txt"
echo Checking SNI candidates from "%~dp0sni-proxies.txt"...
echo.
"%~dp0spotifast.exe" --sni-list "%~dp0sni-proxies.txt" --sni-check > "%REPORT%" 2>&1
set "EXIT_CODE=%ERRORLEVEL%"
if exist "%REPORT%" (
  type "%REPORT%"
  del /q "%REPORT%" >nul 2>&1
)
echo.
if "%EXIT_CODE%"=="0" (
  echo [OK] SNI check succeeded.
) else (
  echo [FAIL] SNI check failed with exit code %EXIT_CODE%.
)
pause
exit /b %EXIT_CODE%
