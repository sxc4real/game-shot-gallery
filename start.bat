@echo off
setlocal
cd /d "%~dp0"
chcp 65001 >nul

where python >nul 2>nul
if errorlevel 1 (
  echo [!] 未找到 Python，请先安装 Python 3.9+ 并加入 PATH
  pause
  exit /b 1
)

if not exist ".venv\Scripts\python.exe" (
  echo [i] 首次运行：创建虚拟环境并安装依赖（稍等一两分钟）...
  python -m venv .venv
  if errorlevel 1 (
    echo [!] 虚拟环境创建失败
    pause
    exit /b 1
  )
  ".venv\Scripts\python.exe" -m pip install -r requirements.txt -i https://pypi.tuna.tsinghua.edu.cn/simple
  if errorlevel 1 ".venv\Scripts\python.exe" -m pip install -r requirements.txt
)

".venv\Scripts\python.exe" server.py
pause
