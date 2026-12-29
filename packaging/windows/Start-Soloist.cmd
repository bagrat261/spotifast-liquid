@echo off
setlocal
start "" "%~dp0spotifast.exe" --sni-list "%~dp0sni-proxies.txt"
