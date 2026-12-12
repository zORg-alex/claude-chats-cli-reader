@echo off
if not exist "%~dp0target\release\claude-chats.exe" (
  >&2 echo claude-chats: executable missing. Run cargo build --release --locked in the reader folder.
  exit /b 1
)
"%~dp0target\release\claude-chats.exe" %*
