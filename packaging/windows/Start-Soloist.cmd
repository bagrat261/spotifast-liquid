@echo off
setlocal
start "" "%~dp0spotifast.exe" --no-librespot --sni-list "%~dp0sni-proxies.txt"
