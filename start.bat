@echo off
setlocal
title Shoreline Care OS Launcher
cd /d "%~dp0"
rem Canonical launcher: starts the localhost backend on port 4000,
rem health-checks it, then opens the browser. See launcher.js.
rem For development use: npm run dev:all
node launcher.js %*
if %errorlevel% neq 0 (
    echo.
    echo [X] Launcher exited with error code %errorlevel%. See launcher.log.
    pause
)
exit /b %errorlevel%
