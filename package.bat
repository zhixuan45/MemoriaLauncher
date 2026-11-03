@echo off
chcp 65001 >nul
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0package.ps1"
set "PACKAGE_EXIT=%ERRORLEVEL%"
if %PACKAGE_EXIT% neq 0 (
    echo.
    echo 打包失败，请检查上方错误提示。
    pause
    exit /b %PACKAGE_EXIT%
)
pause
exit /b 0
