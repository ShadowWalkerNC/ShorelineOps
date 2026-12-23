' Shoreline Care OS - Silent Launcher
' Runs the canonical launcher hidden. launcher.js writes launcher.log
' and shows a message box on failure, so silent mode never fails invisibly.
Set WshShell = CreateObject("WScript.Shell")
WshShell.CurrentDirectory = CreateObject("Scripting.FileSystemObject").GetParentFolderName(WScript.ScriptFullName)
WshShell.Run "node launcher.js --silent", 0, False
Set WshShell = Nothing
