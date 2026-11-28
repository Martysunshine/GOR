@echo off
rem One-command start for GOR: builds if needed, then launches the app.
rem   dev            build + launch
rem   dev -No3d      without the 3D view
rem   dev -Release   optimised build
rem   dev -Smoke     headless smoke test
rem   dev -SkipBuild launch last build
pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\dev.ps1" %*
