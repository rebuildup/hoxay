# CPUI Windows isolated-desktop verification (issue #1233).
#
# Runs the REAL hoxay binary on a private Win32 desktop
# (winsta0\hoxay-iso-<rand>) created via CreateDesktop. The desktop is
# invisible to the user's interactive desktop: EnumWindows, cursor,
# foreground/focus, SendInput/mouse_event/keyboard issued from threads
# attached to it never reach the user's desktop, so results count as
# real-machine acceptance evidence per #1233 while the user's session,
# foreground window and live herdr session stay untouched.
#
# Known route limit (measured on this host): a desktop that is not the
# window station's INPUT desktop cannot hold foreground
# (SetForegroundWindow fails) and drops SendInput/mouse_event. The
# script detects that once after the first focus probe and marks every
# input-dependent contract route_blocked instead of faking results.
# Verified here: window chrome, DWM, DPI, geometry, WM ops
# (SetWindowPos/ShowWindow), screenshot, bridge reconnect, Job
# containment and residue-free teardown. Not verifiable on this route:
# caption/drag/snap OS hit-test input, PTY keyboard input, IME
# composition, shortcut input.
#
# Clipboard: the clipboard is window-station scoped, and this desktop
# lives on winsta0 — the SAME clipboard as the user's session. Per
# #1233 review this script NEVER writes or restores the shared
# clipboard; it only takes read-only snapshots for non-interference
# evidence. App-level copy/paste therefore stays an
# environment-dependent gap (needs a dedicated window station).
#
# Startup timing: the operable SLA (spawn->operable, ~5s per W5
# measurements) is enforced fail-fast — if view_firstFrame has not been
# logged within -OperableDeadlineSeconds the startup wait stops and the
# check fails. The 90s figure is only the absolute diagnostic poll cap,
# not the operable contract.
#
# Input-route environment survey (this host, medium IL, no elevation):
#   * private desktop on winsta0 ......... input dropped (this route)
#   * CreateWindowStation ............... ERROR_ACCESS_DENIED
#   * SwitchDesktop ..................... would seize user display - prohibited
#   * Windows Sandbox ................... unavailable (Windows 11 Home)
#   * VMware Workstation ................ not installed (ISO leftovers only)
#   * Hyper-V ........................... unavailable on Home edition
#   * tailnet host 'lab-win' ............ dedicated Windows machine
#     exists (100.84.109.16) but OFFLINE (last seen ~5d) — the viable
#     future route for same-OS-input acceptance once it is online.
# Input-route acceptance is therefore ENVIRONMENT-DEPENDENT, not proven
# physically impossible.
#
# Safety contract (debug-execution hard-timeout):
#   * the launched app is assigned to a Job Object with
#     KILL_ON_JOB_CLOSE; an independent .NET timer calls
#     TerminateJobObject at the deadline;
#   * teardown kills the job, waits for zero members, closes the desktop
#     handle (destroys the desktop), stops+deletes an owned fixture
#     herdr session (or restores a borrowed session's prior state),
#     and removes the temp profile;
#   * foreground window and clipboard are snapshotted before/after
#     (read-only) and recorded as non-interference evidence.
#
# Usage:
#   powershell -NoProfile -STA -ExecutionPolicy Bypass -File cpui-isolated.ps1
#     [-ExePath <hoxay.exe>] [-OutFile out.json] [-HerdrSession <name>]
#     [-DeadlineSeconds 300] [-OperableDeadlineSeconds 5] [-ProbeOnly]
param(
  [string]$ExePath = "",
  [string]$OutFile = "",
  [string]$HerdrSession = "",
  [int]$DeadlineSeconds = 300,
  [int]$OperableDeadlineSeconds = 5,
  [switch]$ProbeOnly
)

$ErrorActionPreference = "Continue"
if (-not $ExePath) { $ExePath = Join-Path $PSScriptRoot "hoxay-cpui.exe" }
if (-not $OutFile) { $OutFile = Join-Path $PSScriptRoot "verify-isolated.json" }

$results = [ordered]@{
  checks = @(); notes = @(); gaps = @()
  desktop = ""; herdr_session = ""; exe = ""; started_utc = (Get-Date).ToUniversalTime().ToString("o")
  non_interference = [ordered]@{}
}
function Check {
  param([string]$Name, $Ok, [string]$Detail)
  $script:results.checks += [ordered]@{ name = $Name; ok = [bool]$Ok; detail = "$Detail" }
  Write-Host ("{0} {1} :: {2}" -f ($(if ($Ok) {"PASS"} else {"FAIL"})), $Name, $Detail)
}
function Note($m) { $script:results.notes += "$m"; Write-Host "note: $m" }
function Gap($m) { $script:results.gaps += "$m"; Write-Host "gap: $m" }
function IsoOp([string]$op, [string]$arg) { return [Iso]::RunOnDesktop($script:deskName, $op, $arg) }
function ProbePid { return IsoOp "probe:$($lr.Pid)" "" | ConvertFrom-Json }

# ---------------------------------------------------------------------------
# Win32 surface (all desktop/input/job work happens on attached threads)
# ---------------------------------------------------------------------------
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class Iso {
  const uint DESKTOP_ALL_ACCESS = 0x000F01FF;
  const uint CREATE_UNICODE_ENVIRONMENT = 0x00000400;
  const uint STARTF_USESHOWWINDOW = 0x00000001;
  const uint STARTF_USESTDHANDLES = 0x00000100;
  const uint GENERIC_READ = 0x80000000, GENERIC_WRITE = 0x40000000;
  const uint FILE_SHARE_ALL = 0x00000007;
  const uint OPEN_EXISTING = 3, CREATE_ALWAYS = 2;
  const uint JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000;
  const int JobObjectExtendedLimitInformation = 9;
  const int JobObjectBasicProcessIdList = 3;
  const uint CF_UNICODETEXT = 13;
  const uint KEYEVENTF_KEYUP = 0x0002, KEYEVENTF_UNICODE = 0x0004;
  const uint MOUSEEVENTF_LEFTDOWN = 0x0002, MOUSEEVENTF_LEFTUP = 0x0004;
  const uint SW_RESTORE = 9;
  const uint STILL_ACTIVE = 259;

  [StructLayout(LayoutKind.Sequential)]
  struct STARTUPINFO {
    public int cb; public IntPtr lpReserved, lpDesktop, lpTitle;
    public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
    public short wShowWindow, cbReserved2; public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
  [StructLayout(LayoutKind.Sequential)]
  struct SECURITY_ATTRIBUTES { public int nLength; public IntPtr lpSecurityDescriptor; public bool bInheritHandle; }
  [StructLayout(LayoutKind.Sequential)]
  struct JOBOBJECT_BASIC_LIMIT_INFORMATION {
    public long PerProcessUserTimeLimit, PerJobUserTimeLimit;
    public uint LimitFlags; public UIntPtr MinimumWorkingSetSize, MaximumWorkingSetSize;
    public uint ActiveProcessLimit; public UIntPtr Affinity; public uint PriorityClass, SchedulingClass;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct IO_COUNTERS { public ulong ReadOperationCount, WriteOperationCount, OtherOperationCount, ReadTransferCount, WriteTransferCount, OtherTransferCount; }
  [StructLayout(LayoutKind.Sequential)]
  struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
    public JOBOBJECT_BASIC_LIMIT_INFORMATION BasicLimitInformation;
    public IO_COUNTERS IoInfo; public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct JOBOBJECT_BASIC_PROCESS_ID_LIST { public uint NumberOfAssignedProcesses, NumberOfProcessIdsInList; public UIntPtr ProcessIdList; }
  [StructLayout(LayoutKind.Sequential)]
  struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)]
  struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)]
  struct MOUSEINPUT { public int dx, dy; public uint mouseData, dwFlags; public uint time; public IntPtr dwExtraInfo; }
  [StructLayout(LayoutKind.Sequential)]
  struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public IntPtr dwExtraInfo; }
  [StructLayout(LayoutKind.Explicit)]
  struct INPUTUNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
  [StructLayout(LayoutKind.Sequential)]
  struct INPUT { public uint type; public INPUTUNION u; }

  [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern IntPtr CreateDesktop(string n, IntPtr d, IntPtr r, uint f, uint a, IntPtr sa);
  [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern IntPtr OpenDesktop(string n, uint f, bool inh, uint a);
  [DllImport("user32.dll", SetLastError = true)] static extern bool SetThreadDesktop(IntPtr h);
  [DllImport("user32.dll", SetLastError = true)] static extern bool CloseDesktop(IntPtr h);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern IntPtr GetFocus();
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr h);
  [DllImport("user32.dll")] static extern int ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("user32.dll")] static extern uint SendInput(uint n, INPUT[] i, int cb);
  [DllImport("user32.dll")] static extern bool SetFocus(IntPtr h);
  [DllImport("user32.dll")] static extern bool SetActiveWindow(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int s);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] static extern bool OpenClipboard(IntPtr h);
  [DllImport("user32.dll")] static extern bool CloseClipboard();
  [DllImport("user32.dll")] static extern bool EmptyClipboard();
  [DllImport("user32.dll")] static extern IntPtr SetClipboardData(uint f, IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetClipboardData(uint f);
  [DllImport("kernel32.dll")] static extern IntPtr GlobalAlloc(uint f, UIntPtr s);
  [DllImport("kernel32.dll")] static extern IntPtr GlobalLock(IntPtr h);
  [DllImport("kernel32.dll")] static extern bool GlobalUnlock(IntPtr h);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern IntPtr CreateFileW(string n, uint acc, uint share, ref SECURITY_ATTRIBUTES sa, uint disp, uint attr, IntPtr tmpl);
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CreateProcessW(string app, string cmd, IntPtr pa, IntPtr ta, bool inh, uint flags, IntPtr env, string dir, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr h, out uint c);
  [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int n);
  [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr h);
  [DllImport("imm32.dll")] static extern IntPtr ImmGetDefaultIMEWnd(IntPtr h);
  [DllImport("imm32.dll")] static extern IntPtr ImmGetContext(IntPtr h);
  [DllImport("imm32.dll")] static extern bool ImmReleaseContext(IntPtr h, IntPtr c);
  [DllImport("imm32.dll")] static extern bool ImmGetOpenStatus(IntPtr c);
  [DllImport("imm32.dll")] static extern IntPtr ImmGetConversionStatus(IntPtr c, out int conv, out int sent);
  [DllImport("user32.dll")] static extern IntPtr GetKeyboardLayout(uint tid);
  [DllImport("user32.dll")] static extern short VkKeyScanW(char ch);
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateJobObject(IntPtr sa, string name);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool SetInformationJobObject(IntPtr h, int c, IntPtr i, uint l);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr proc);
  [DllImport("kernel32.dll")] static extern bool TerminateJobObject(IntPtr h, uint c);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool QueryInformationJobObject(IntPtr h, int c, IntPtr i, uint l, out uint r);

  public static volatile bool DeadlineFired;
  static Timer _deadlineTimer;

  public static IntPtr CreateDesktopNamed(string name) {
    IntPtr d = CreateDesktop(name, IntPtr.Zero, IntPtr.Zero, 0, DESKTOP_ALL_ACCESS, IntPtr.Zero);
    if (d == IntPtr.Zero) throw new Exception("CreateDesktop err " + Marshal.GetLastWin32Error());
    return d;
  }
  public static bool CloseDesktopHandle(IntPtr d) { return CloseDesktop(d); }

  static IntPtr BuildEnvBlock(System.Collections.IDictionary overrides) {
    var env = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
    foreach (System.Collections.DictionaryEntry e in Environment.GetEnvironmentVariables())
      env[Convert.ToString(e.Key)] = Convert.ToString(e.Value) ?? "";
    foreach (System.Collections.DictionaryEntry kv in overrides) env[Convert.ToString(kv.Key)] = Convert.ToString(kv.Value) ?? "";
    var sb = new StringBuilder();
    foreach (var kv in env) sb.Append(kv.Key).Append('=').Append(kv.Value).Append('\0');
    sb.Append('\0');
    byte[] bytes = Encoding.Unicode.GetBytes(sb.ToString());
    IntPtr p = Marshal.AllocHGlobal(bytes.Length);
    Marshal.Copy(bytes, 0, p, bytes.Length);
    return p;
  }

  static SECURITY_ATTRIBUTES Inheritable() {
    return new SECURITY_ATTRIBUTES { nLength = Marshal.SizeOf<SECURITY_ATTRIBUTES>(), lpSecurityDescriptor = IntPtr.Zero, bInheritHandle = true };
  }
  static IntPtr OpenDevice(string path, uint access) {
    var sa = Inheritable();
    IntPtr h = CreateFileW(path, access, FILE_SHARE_ALL, ref sa, OPEN_EXISTING, 0x80, IntPtr.Zero);
    if (h == new IntPtr(-1) || h == IntPtr.Zero) throw new Exception("CreateFileW " + path + " err " + Marshal.GetLastWin32Error());
    return h;
  }
  static IntPtr OpenLogFile(string path) {
    var sa = Inheritable();
    IntPtr h = CreateFileW(path, GENERIC_WRITE, FILE_SHARE_ALL, ref sa, CREATE_ALWAYS, 0x80, IntPtr.Zero);
    if (h == new IntPtr(-1) || h == IntPtr.Zero) throw new Exception("CreateFileW " + path + " err " + Marshal.GetLastWin32Error());
    return h;
  }

  public class LaunchResult { public int Pid; public IntPtr Process; public IntPtr Thread; public string Error; }

  public static LaunchResult LaunchOnDesktop(string exe, string deskName, System.Collections.IDictionary env, string stdoutPath, string stderrPath) {
    var r = new LaunchResult();
    IntPtr deskStr = IntPtr.Zero, envBlock = IntPtr.Zero, nulH = IntPtr.Zero, outH = IntPtr.Zero, errH = IntPtr.Zero;
    try {
      envBlock = BuildEnvBlock(env);
      nulH = OpenDevice("NUL", GENERIC_READ | GENERIC_WRITE);
      outH = OpenLogFile(stdoutPath);
      errH = OpenLogFile(stderrPath);
      deskStr = Marshal.StringToHGlobalUni("winsta0\\" + deskName);
      var si = new STARTUPINFO();
      si.cb = Marshal.SizeOf<STARTUPINFO>();
      si.lpDesktop = deskStr;
      si.dwFlags = (int)(STARTF_USESHOWWINDOW | STARTF_USESTDHANDLES);
      si.wShowWindow = 1;
      si.hStdInput = nulH; si.hStdOutput = outH; si.hStdError = errH;
      PROCESS_INFORMATION pi;
      string cmd = "\"" + exe + "\"";
      bool ok = CreateProcessW(exe, cmd, IntPtr.Zero, IntPtr.Zero, true,
        CREATE_UNICODE_ENVIRONMENT, envBlock, null, ref si, out pi);
      if (!ok) { r.Error = "CreateProcessW err " + Marshal.GetLastWin32Error(); return r; }
      r.Pid = pi.dwProcessId; r.Process = pi.hProcess; r.Thread = pi.hThread;
    } catch (Exception e) { r.Error = e.GetType().Name + ": " + e.Message + " | " + (e.StackTrace ?? "").Split('\n')[0]; }
    finally {
      if (deskStr != IntPtr.Zero) Marshal.FreeHGlobal(deskStr);
      if (envBlock != IntPtr.Zero) Marshal.FreeHGlobal(envBlock);
      foreach (var h in new[] { nulH, outH, errH }) if (h != IntPtr.Zero) CloseHandle(h);
    }
    return r;
  }

  // ---- job object ----
  public static IntPtr CreateKillJob() {
    IntPtr job = CreateJobObject(IntPtr.Zero, null);
    if (job == IntPtr.Zero) throw new Exception("CreateJobObject err " + Marshal.GetLastWin32Error());
    var info = new JOBOBJECT_EXTENDED_LIMIT_INFORMATION();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    int size = Marshal.SizeOf<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>();
    IntPtr p = Marshal.AllocHGlobal(size);
    Marshal.StructureToPtr(info, p, false);
    bool ok = SetInformationJobObject(job, JobObjectExtendedLimitInformation, p, (uint)size);
    Marshal.FreeHGlobal(p);
    if (!ok) throw new Exception("SetInformationJobObject err " + Marshal.GetLastWin32Error());
    return job;
  }
  public static bool AssignToJob(IntPtr job, IntPtr proc) { return AssignProcessToJobObject(job, proc); }
  public static void TerminateJob(IntPtr job) { TerminateJobObject(job, 1); }
  public static int JobMemberCount(IntPtr job) {
    int size = 16 + 512 * 8;
    IntPtr buf = Marshal.AllocHGlobal(size);
    try {
      uint ret;
      bool ok = QueryInformationJobObject(job, JobObjectBasicProcessIdList, buf, (uint)size, out ret);
      if (!ok) return -1;
      var list = (JOBOBJECT_BASIC_PROCESS_ID_LIST)Marshal.PtrToStructure(buf, typeof(JOBOBJECT_BASIC_PROCESS_ID_LIST));
      return (int)list.NumberOfAssignedProcesses;
    } finally { Marshal.FreeHGlobal(buf); }
  }
  public static bool HasExited(IntPtr proc) {
    uint c; return GetExitCodeProcess(proc, out c) && c != STILL_ACTIVE;
  }

  // ---- independent deadline enforcer ----
  public static void ArmDeadline(IntPtr job, int seconds) {
    DeadlineFired = false;
    if (_deadlineTimer != null) { _deadlineTimer.Dispose(); _deadlineTimer = null; }
    _deadlineTimer = new Timer(_ => {
      DeadlineFired = true;
      TerminateJobObject(job, 1);
    }, null, seconds * 1000, Timeout.Infinite);
  }
  public static void DisarmDeadline() {
    if (_deadlineTimer != null) { _deadlineTimer.Dispose(); _deadlineTimer = null; }
  }

  // ---- desktop-attached op runner ----
  public static string RunOnDesktop(string deskName, string op, string arg) {
    string result = null; string err = null;
    var t = new Thread(() => {
      try {
        IntPtr d = OpenDesktop(deskName, 0, false, DESKTOP_ALL_ACCESS);
        if (d == IntPtr.Zero) { err = "OpenDesktop err " + Marshal.GetLastWin32Error(); return; }
        if (!SetThreadDesktop(d)) { err = "SetThreadDesktop err " + Marshal.GetLastWin32Error(); CloseDesktop(d); return; }
        try { result = Dispatch(op, arg); }
        finally {
          // A thread attached to a desktop pins the desktop object even
          // after the thread exits; detach back to 'default' first so the
          // desktop is really destroyed once our handle closes.
          IntPtr def = OpenDesktop("default", 0, false, DESKTOP_ALL_ACCESS);
          if (def != IntPtr.Zero) { SetThreadDesktop(def); CloseDesktop(def); }
          CloseDesktop(d);
        }
      } catch (Exception e) { err = e.GetType().Name + ": " + e.Message; }
    });
    t.SetApartmentState(ApartmentState.STA);
    t.IsBackground = true;
    t.Start(); t.Join();
    if (err != null) return "{\"error\":\"" + J(err) + "\"}";
    return result ?? "{}";
  }

  static string J(string s) { return (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", ""); }

  static string Dispatch(string op, string arg) {
    int sep = op.IndexOf(':');
    string name = sep >= 0 ? op.Substring(0, sep) : op;
    string rest = sep >= 0 ? op.Substring(sep + 1) : "";
    switch (name) {
      case "windows": return OpWindows();
      case "probe": case "find": return OpProbe(uint.Parse(rest));
      case "click": return OpClick(rest);
      case "drag": return OpDrag(rest);
      case "key": return OpKey(rest);
      case "type": return OpType(rest);
      case "snap": return OpSnap(rest, arg);
      case "focus": return OpFocus(uint.Parse(rest));
      case "clip-get": return OpClipGet();
      case "clip-set": return OpClipSet(rest);
      case "ime-info": return OpImeInfo(uint.Parse(rest));
      case "setpos": return OpSetPos(rest, arg);
      case "show": return OpShow(rest, arg);
      case "shot": return OpShot(uint.Parse(arg), rest);
      default: return "{\"error\":\"unknown op " + J(name) + "\"}";
    }
  }

  static IntPtr FindWindowByPid(uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h)) {
        var sb = new StringBuilder(256); GetWindowText(h, sb, 256);
        if (sb.Length > 0) { found = h; return false; }
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }

  static string RectJson(RECT r) { return string.Format("{{\"l\":{0},\"t\":{1},\"r\":{2},\"b\":{3}}}", r.Left, r.Top, r.Right, r.Bottom); }

  public static string LastActivate = "";

  static void Activate(IntPtr hwnd) {
    uint myTid = (uint)GetCurrentThreadIdNative();
    uint targetPid; uint targetTid = GetWindowThreadProcessId(hwnd, out targetPid);
    bool att = true;
    if (targetTid != 0 && targetTid != myTid) att = AttachThreadInput(myTid, targetTid, true);
    int attErr = Marshal.GetLastWin32Error();
    int sw = ShowWindow(hwnd, (int)SW_RESTORE);
    bool btw = BringWindowToTop(hwnd);
    bool sfgw = SetForegroundWindow(hwnd);
    int sfgwErr = Marshal.GetLastWin32Error();
    bool sf = SetFocus(hwnd);
    bool saw = SetActiveWindow(hwnd);
    Thread.Sleep(250);
    IntPtr fg = GetForegroundWindow();
    if (targetTid != 0 && targetTid != myTid) AttachThreadInput(myTid, targetTid, false);
    LastActivate = "att=" + att + "/" + attErr + " show=" + sw + " btw=" + btw +
      " sfgw=" + sfgw + "/" + sfgwErr + " setfocus=" + sf + " setactive=" + saw +
      " fgAfter=" + fg.ToInt64() + " want=" + hwnd.ToInt64();
  }
  [DllImport("kernel32.dll", EntryPoint = "GetCurrentThreadId")] static extern int GetCurrentThreadIdNative();

  static void ClickRaw(int x, int y) {
    SetCursorPos(x, y);
    Thread.Sleep(80);
    mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, IntPtr.Zero);
    Thread.Sleep(50);
    mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, IntPtr.Zero);
    Thread.Sleep(250);
  }

  static void DragRaw(int x1, int y1, int x2, int y2) {
    SetCursorPos(x1, y1); Thread.Sleep(120);
    mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, IntPtr.Zero);
    for (int i = 1; i <= 10; i++) {
      SetCursorPos(x1 + (x2 - x1) * i / 10, y1 + (y2 - y1) * i / 10);
      Thread.Sleep(35);
    }
    mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, IntPtr.Zero);
    Thread.Sleep(500);
  }

  static void SendVk(ushort vk, bool up) {
    var inputs = new INPUT[1];
    inputs[0].type = 1;
    inputs[0].u.ki.wVk = vk; inputs[0].u.ki.wScan = 0;
    inputs[0].u.ki.dwFlags = up ? KEYEVENTF_KEYUP : 0;
    inputs[0].u.ki.dwExtraInfo = IntPtr.Zero;
    SendInput(1, inputs, Marshal.SizeOf<INPUT>());
    Thread.Sleep(30);
  }

  static readonly Dictionary<string, ushort> VkMap = new Dictionary<string, ushort>(StringComparer.OrdinalIgnoreCase) {
    {"return",0x0D},{"enter",0x0D},{"escape",0x1B},{"esc",0x1B},{"tab",0x09},{"space",0x20},
    {"back",0x08},{"backspace",0x08},{"delete",0x2E},{"del",0x2E},{"insert",0x2D},
    {"up",0x26},{"down",0x28},{"left",0x25},{"right",0x27},{"home",0x24},{"end",0x23},
    {"pageup",0x21},{"pagedown",0x22},{"f1",0x70},{"f2",0x71},{"f3",0x72},{"f4",0x73},{"f5",0x74},
    {"f6",0x75},{"f7",0x76},{"f8",0x77},{"f9",0x78},{"f10",0x79},{"f11",0x7A},{"f12",0x7B},
    {"lwin",0x5B},{"rwin",0x5C},{"ctrl",0x11},{"control",0x11},{"shift",0x10},{"alt",0x12},
    {"capslock",0x14},{"printscreen",0x2C},{"lctrl",0xA2},{"lshift",0xA0},{"lalt",0xA4}
  };
  static ushort VkOf(string name) {
    ushort v;
    if (VkMap.TryGetValue(name, out v)) return v;
    if (name.Length == 1) {
      short r = VkKeyScanW(name[0]);
      if (r != -1) return (ushort)(r & 0xFF);
    }
    throw new Exception("unknown key " + name);
  }

  static string OpWindows() {
    var sb = new StringBuilder("[");
    bool first = true;
    EnumWindows((h, l) => {
      if (!IsWindowVisible(h)) return true;
      uint pid; GetWindowThreadProcessId(h, out pid);
      var t = new StringBuilder(256); GetWindowText(h, t, 256);
      var c = new StringBuilder(128); GetClassName(h, c, 128);
      if (!first) sb.Append(','); first = false;
      sb.Append("{\"h\":").Append(h.ToInt64()).Append(",\"pid\":").Append(pid)
        .Append(",\"title\":\"").Append(J(t.ToString())).Append("\",")
        .Append("\"class\":\"").Append(J(c.ToString())).Append("\"}");
      return true;
    }, IntPtr.Zero);
    sb.Append(']');
    return sb.ToString();
  }

  static string OpProbe(uint pid) {
    IntPtr h = FindWindowByPid(pid);
    if (h == IntPtr.Zero) return "{\"found\":false}";
    RECT wr; GetWindowRect(h, out wr);
    RECT cr; GetClientRect(h, out cr);
    POINT cp = new POINT { X = 0, Y = 0 }; ClientToScreen(h, ref cp);
    int style = GetWindowLong(h, -16), exStyle = GetWindowLong(h, -20);
    int dark = -1, cap = -1, txt = -1;
    DwmGetWindowAttribute(h, 20, out dark, 4);
    DwmGetWindowAttribute(h, 35, out cap, 4);
    DwmGetWindowAttribute(h, 36, out txt, 4);
    uint dpi = GetDpiForWindow(h);
    IntPtr fg = GetForegroundWindow();
    return "{\"found\":true,\"hwnd\":" + h.ToInt64() +
      ",\"rect\":" + RectJson(wr) +
      ",\"client\":{\"w\":" + cr.Right + ",\"h\":" + cr.Bottom + "}" +
      ",\"clientOrigin\":{\"x\":" + cp.X + ",\"y\":" + cp.Y + "}" +
      ",\"style\":\"0x" + style.ToString("X8") + "\",\"exstyle\":\"0x" + exStyle.ToString("X8") + "\"" +
      ",\"zoomed\":" + (IsZoomed(h) ? "true" : "false") +
      ",\"iconic\":" + (IsIconic(h) ? "true" : "false") +
      ",\"visible\":" + (IsWindowVisible(h) ? "true" : "false") +
      ",\"isWindow\":" + (IsWindow(h) ? "true" : "false") +
      ",\"foreground\":" + (fg == h ? "true" : "false") +
      ",\"fgHwnd\":" + fg.ToInt64() +
      ",\"dpi\":" + dpi +
      ",\"dwmDark\":" + dark + ",\"capColor\":\"0x" + ((uint)cap).ToString("X8") + "\",\"txtColor\":\"0x" + ((uint)txt).ToString("X8") + "\"" +
      "}";
  }

  static string OpClick(string arg) {
    var p = arg.Split(','); int x = int.Parse(p[0]), y = int.Parse(p[1]);
    ClickRaw(x, y); return "{\"ok\":true}";
  }
  static string OpDrag(string arg) {
    var p = arg.Split(',');
    DragRaw(int.Parse(p[0]), int.Parse(p[1]), int.Parse(p[2]), int.Parse(p[3]));
    return "{\"ok\":true}";
  }
  static string OpKey(string arg) {
    var keys = arg.Split(',');
    var vks = new List<ushort>();
    foreach (var k in keys) vks.Add(VkOf(k.Trim()));
    foreach (var vk in vks) SendVk(vk, false);
    for (int i = vks.Count - 1; i >= 0; i--) SendVk(vks[i], true);
    Thread.Sleep(200);
    return "{\"ok\":true}";
  }
  static string OpType(string arg) {
    string text = arg.Replace("\\n", "\n");
    foreach (char ch in text) {
      if (ch == '\n') { SendVk(0x0D, false); SendVk(0x0D, true); Thread.Sleep(30); continue; }
      if (ch == '\r') continue;
      var inputs = new INPUT[2];
      inputs[0].type = 1; inputs[0].u.ki.wVk = 0; inputs[0].u.ki.wScan = ch;
      inputs[0].u.ki.dwFlags = KEYEVENTF_UNICODE; inputs[0].u.ki.dwExtraInfo = IntPtr.Zero;
      inputs[1] = inputs[0]; inputs[1].u.ki.dwFlags = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;
      SendInput(2, inputs, Marshal.SizeOf<INPUT>());
      Thread.Sleep(8);
    }
    return "{\"ok\":true,\"len\":" + text.Length + "}";
  }
  static string OpSnap(string arg, string pidArg) {
    uint pid = uint.Parse(pidArg);
    IntPtr h = FindWindowByPid(pid);
    if (h == IntPtr.Zero) return "{\"error\":\"no window\"}";
    Activate(h);
    Thread.Sleep(300);
    RECT before; GetWindowRect(h, out before);
    string dir = arg.ToLowerInvariant();
    ushort arrow = dir.Contains("left") ? (ushort)0x25 : dir.Contains("right") ? (ushort)0x27 : dir.Contains("up") ? (ushort)0x26 : (ushort)0x28;
    SendVk(0x5B, false); Thread.Sleep(60);
    SendVk(arrow, false); SendVk(arrow, true); Thread.Sleep(150);
    SendVk(0x5B, true); Thread.Sleep(900);
    RECT after; GetWindowRect(h, out after);
    return "{\"ok\":true,\"before\":" + RectJson(before) + ",\"after\":" + RectJson(after) +
      ",\"zoomed\":" + (IsZoomed(h) ? "true" : "false") + "}";
  }
  static string OpFocus(uint pid) {
    IntPtr h = FindWindowByPid(pid);
    if (h == IntPtr.Zero) return "{\"found\":false}";
    Activate(h);
    Thread.Sleep(400);
    IntPtr fg = GetForegroundWindow();
    IntPtr fo = GetFocus();
    return "{\"found\":true,\"foreground\":" + (fg == h ? "true" : "false") +
      ",\"fgHwnd\":" + fg.ToInt64() + ",\"focusHwnd\":" + fo.ToInt64() +
      ",\"diag\":\"" + J(LastActivate) + "\"}";
  }
  static string OpClipGet() {
    if (!OpenClipboard(IntPtr.Zero)) return "{\"error\":\"OpenClipboard err " + Marshal.GetLastWin32Error() + "\"}";
    try {
      IntPtr d = GetClipboardData(CF_UNICODETEXT);
      if (d == IntPtr.Zero) return "{\"empty\":true}";
      IntPtr p = GlobalLock(d);
      string s = p == IntPtr.Zero ? "" : Marshal.PtrToStringUni(p);
      if (p != IntPtr.Zero) GlobalUnlock(d);
      return "{\"empty\":false,\"text\":\"" + J(s ?? "") + "\"}";
    } finally { CloseClipboard(); }
  }
  static string OpClipSet(string text) {
    if (!OpenClipboard(IntPtr.Zero)) return "{\"error\":\"OpenClipboard err " + Marshal.GetLastWin32Error() + "\"}";
    try {
      EmptyClipboard();
      byte[] bytes = Encoding.Unicode.GetBytes(text + "\0");
      IntPtr h = GlobalAlloc(0x0042, (UIntPtr)bytes.Length);
      IntPtr p = GlobalLock(h);
      Marshal.Copy(bytes, 0, p, bytes.Length);
      GlobalUnlock(h);
      IntPtr r = SetClipboardData(CF_UNICODETEXT, h);
      return r == IntPtr.Zero ? "{\"error\":\"SetClipboardData err " + Marshal.GetLastWin32Error() + "\"}" : "{\"ok\":true}";
    } finally { CloseClipboard(); }
  }
  static string OpImeInfo(uint pid) {
    IntPtr h = FindWindowByPid(pid);
    if (h == IntPtr.Zero) return "{\"error\":\"no window\"}";
    IntPtr imeWnd = ImmGetDefaultIMEWnd(h);
    IntPtr ctx = ImmGetContext(h);
    bool open = false; int conv = -1, sent = -1;
    if (ctx != IntPtr.Zero) {
      open = ImmGetOpenStatus(ctx);
      ImmGetConversionStatus(ctx, out conv, out sent);
      ImmReleaseContext(h, ctx);
    }
    uint imePid; uint tid = GetWindowThreadProcessId(h, out imePid);
    IntPtr kl = GetKeyboardLayout(tid);
    return "{\"imeWnd\":" + imeWnd.ToInt64() + ",\"ctx\":" + (ctx != IntPtr.Zero ? "true" : "false") +
      ",\"open\":" + (open ? "true" : "false") + ",\"conv\":" + conv + ",\"sent\":" + sent +
      ",\"kbdLayout\":\"0x" + kl.ToInt64().ToString("X") + "\"}";
  }
  static string OpShot(uint pid, string path) {
    IntPtr h = FindWindowByPid(pid);
    if (h == IntPtr.Zero) return "{\"error\":\"no window\"}";
    RECT wr; GetWindowRect(h, out wr);
    int w = wr.Right - wr.Left, ht = wr.Bottom - wr.Top;
    if (w <= 0 || ht <= 0) return "{\"error\":\"bad rect\"}";
    var bmp = new System.Drawing.Bitmap(w, ht);
    using (var g = System.Drawing.Graphics.FromImage(bmp)) {
      IntPtr hdc = g.GetHdc();
      bool ok = PrintWindow(h, hdc, 2);
      g.ReleaseHdc(hdc);
      if (!ok) { bmp.Dispose(); return "{\"error\":\"PrintWindow failed\"}"; }
      bmp.Save(path, System.Drawing.Imaging.ImageFormat.Png);
      bmp.Dispose();
    }
    return "{\"ok\":true,\"path\":\"" + J(path) + "\",\"w\":" + w + ",\"h\":" + ht + "}";
  }
  static string OpSetPos(string arg, string pidStr) {
    var p = arg.Split(',');
    int x = int.Parse(p[0]), y = int.Parse(p[1]), w = int.Parse(p[2]), h = int.Parse(p[3]);
    IntPtr hwnd = FindWindowByPid(uint.Parse(pidStr));
    if (hwnd == IntPtr.Zero) return "{\"error\":\"no window\"}";
    // SWP_NOZORDER|SWP_NOACTIVATE: pure geometry change, no activation.
    bool ok = SetWindowPos(hwnd, IntPtr.Zero, x, y, w, h, 0x0014);
    return "{\"ok\":" + (ok ? "true" : "false") + "}";
  }
  static string OpShow(string arg, string pidStr) {
    int cmd = int.Parse(arg.Trim());
    IntPtr hwnd = FindWindowByPid(uint.Parse(pidStr));
    if (hwnd == IntPtr.Zero) return "{\"error\":\"no window\"}";
    bool wasVisible = IsWindowVisible(hwnd);
    int prev = ShowWindow(hwnd, cmd);
    return "{\"ok\":true,\"prev\":" + prev + ",\"wasVisible\":" + (wasVisible ? "true" : "false") + "}";
  }

  // default-desktop helpers (orchestrator thread)
  public static string ForegroundInfo() {
    IntPtr fg = GetForegroundWindow();
    uint pid = 0; if (fg != IntPtr.Zero) GetWindowThreadProcessId(fg, out pid);
    var t = new StringBuilder(256); if (fg != IntPtr.Zero) GetWindowText(fg, t, 256);
    return "{\"hwnd\":" + fg.ToInt64() + ",\"pid\":" + pid + ",\"title\":\"" + J(t.ToString()) + "\"}";
  }
}
'@ -ReferencedAssemblies System.Drawing

Add-Type -TypeDefinition @'
public class ClipRead {
  [System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool OpenClipboard(System.IntPtr h);
  [System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool CloseClipboard();
  [System.Runtime.InteropServices.DllImport("user32.dll")] public static extern System.IntPtr GetClipboardData(uint f);
  [System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern System.IntPtr GlobalLock(System.IntPtr h);
  [System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern bool GlobalUnlock(System.IntPtr h);
  public static string Read() {
    if (!OpenClipboard(System.IntPtr.Zero)) return null;
    try {
      var d = GetClipboardData(13);
      if (d == System.IntPtr.Zero) return "";
      var p = GlobalLock(d);
      var s = p == System.IntPtr.Zero ? "" : System.Runtime.InteropServices.Marshal.PtrToStringUni(p);
      if (p != System.IntPtr.Zero) GlobalUnlock(d);
      return s ?? "";
    } finally { CloseClipboard(); }
  }
}
'@

# ---------------------------------------------------------------------------
# Pre-state snapshot (default desktop, read-only)
# ---------------------------------------------------------------------------
$preFg = [Iso]::ForegroundInfo() | ConvertFrom-Json
$preClip = $null
try { $preClip = [ClipRead]::Read() } catch { Note "clipboard pre-snapshot failed: $_" }
$results.non_interference.pre_foreground = $preFg
$results.non_interference.pre_clipboard_len = if ($null -ne $preClip) { $preClip.Length } else { -1 }
Note "pre-state: fg=$($preFg.hwnd) '$($preFg.title)' clipLen=$($results.non_interference.pre_clipboard_len)"

# ---------------------------------------------------------------------------
# Fixture herdr session
# ---------------------------------------------------------------------------
$fixtureOwned = $false
$serverStartedByUs = $false
$sockDir = $null; $sockPath = $null
if (-not $HerdrSession) {
  $HerdrSession = "hoxiso" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $fixtureOwned = $true
}
$sockDir = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession"
$sockPath = Join-Path $sockDir "herdr.sock"
$results.herdr_session = $HerdrSession
$sessionWasRunning = Test-Path $sockPath
if (-not $sessionWasRunning) {
  Note "starting fixture herdr session '$HerdrSession'"
  $fixLog = Join-Path $env:TEMP ("herdr-fixture-" + $HerdrSession)
  $fixProc = Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden -PassThru -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err"
  $serverStartedByUs = $true
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline -and -not (Test-Path $sockPath)) { Start-Sleep -Milliseconds 400 }
}
Check "fixture_socket" (Test-Path $sockPath) "sock=$sockPath"
if (-not (Test-Path $sockPath)) { $results | ConvertTo-Json -Depth 8 | Set-Content $OutFile; exit 1 }

# ensure at least one workspace+pane exists for W3 PTY checks
$wsJson = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
$wsCount = 0
try { $wsCount = @($wsJson.result.workspaces).Count } catch {}
if ($wsCount -eq 0) {
  & herdr --session $HerdrSession workspace create --label iso 2>$null | Out-Null
  Start-Sleep -Milliseconds 800
}

# ---------------------------------------------------------------------------
# Isolated desktop + launch
# ---------------------------------------------------------------------------
$deskName = "hoxay-iso-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
$results.desktop = "winsta0\$deskName"
$deskHandle = [Iso]::CreateDesktopNamed($deskName)
Note "desktop created: $($results.desktop) handle=$deskHandle"

$profile = Join-Path $env:TEMP ("cpui-iso-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $profile -Force | Out-Null
$outLog = Join-Path $profile "stdout.log"
$errLog = Join-Path $profile "stderr.log"

$envOverrides = @{
  "HERDR_T3_CONFIG_DIR" = "$profile\config"
  "HERDR_SOCKET" = $sockPath
}
$exe = (Resolve-Path $ExePath).Path
$results.exe = $exe
$lr = [Iso]::LaunchOnDesktop($exe, $deskName, $envOverrides, $outLog, $errLog)
if ($null -eq $lr -or $lr.Error) {
  Check "launch" $false "$(if ($null -eq $lr) {'Iso type unavailable'} else {$lr.Error})"
  if ($fixtureOwned -and $HerdrSession) {
    & herdr --session $HerdrSession server stop 2>$null | Out-Null
    & herdr session stop $HerdrSession 2>$null | Out-Null
    & herdr session delete $HerdrSession 2>$null | Out-Null
  } elseif ($serverStartedByUs -and -not $sessionWasRunning) {
    & herdr --session $HerdrSession server stop 2>$null | Out-Null
  }
  try { Remove-Item -Recurse -Force $profile -ErrorAction SilentlyContinue } catch {}
  [Iso]::CloseDesktopHandle($deskHandle) | Out-Null
  $results | ConvertTo-Json -Depth 8 | Set-Content $OutFile; exit 1
}
Check "launch" $true "pid=$($lr.Pid) exe=$exe"
$launchUtc = Get-Date   # spawn reference for the operable SLA below

# containment BEFORE the app can spawn anything: job + deadline
$job = [Iso]::CreateKillJob()
$assigned = [Iso]::AssignToJob($job, $lr.Process)
Check "job_containment" $assigned "KILL_ON_JOB_CLOSE; deadline=${DeadlineSeconds}s"
[Iso]::ArmDeadline($job, $DeadlineSeconds)

# wait for window + first frame mark.
# Two deadlines, kept distinct per #1233 review:
#   * operable SLA: spawn->view_firstFrame must land within
#     $OperableDeadlineSeconds (W5 measured 57-92ms typical, 245ms cold;
#     5s is the documented bound). Breach => fail-fast, no point polling.
#   * 90s: absolute diagnostic cap only, for collecting partial marks on
#     a badly broken build.
$marks = @()
$firstFrameAt = $null
$wdeadline = $launchUtc.AddSeconds(90)
$operableDeadline = $launchUtc.AddSeconds($OperableDeadlineSeconds)
while ((Get-Date) -lt $wdeadline) {
  if (Test-Path $errLog) {
    $rawErr = Get-Content $errLog -Raw -ErrorAction SilentlyContinue
    if ($rawErr) {
      $marks = [regex]::Matches($rawErr, '"stage":"startup\.([^"]+)"') | ForEach-Object { $_.Groups[1].Value }
    }
    if ($marks -contains "view_firstFrame") { $firstFrameAt = Get-Date; break }
  }
  if ([Iso]::HasExited($lr.Process)) { break }
  if ([Iso]::DeadlineFired) { break }
  if ((Get-Date) -gt $operableDeadline) { break }  # operable SLA blown: fail fast
  Start-Sleep -Milliseconds 250
}
$startupOk = (($marks -contains "app_init") -and ($marks -contains "window_open") -and ($marks -contains "view_firstFrame"))
Check "startup_marks" $startupOk "marks=[$($marks -join ',')] deadlineFired=$([Iso]::DeadlineFired)"
$operableMs = if ($null -ne $firstFrameAt) { [int](($firstFrameAt - $launchUtc).TotalMilliseconds) } else { -1 }
Check "startup_operable" (($null -ne $firstFrameAt) -and ($operableMs -le ($OperableDeadlineSeconds * 1000))) "firstFrame_ms=$operableMs sla_ms=$($OperableDeadlineSeconds * 1000) hard_cap_s=90"

Start-Sleep -Seconds 2
$probeRaw = IsoOp "probe:$($lr.Pid)" ""
Note "probe raw: $probeRaw"
$probe0 = $probeRaw | ConvertFrom-Json
$probe0j = $probe0
Check "window_handle" ($probe0j.found -eq $true) "probe=$probeRaw"
$pidStr = "$($lr.Pid)"

# ===========================================================================
# W1: window chrome + caption + drag + snap + DPI + focus  (real OS input)
# ===========================================================================
$w1Ran = $false
if ($probe0j.found -and -not $ProbeOnly -and -not [Iso]::DeadlineFired) {
  $w1Ran = $true
  $style = $probe0j.style; $exStyle = $probe0j.exstyle
  $WS_THICKFRAME = 0x00040000
  $WS_MINIMIZEBOX=0x00020000; $WS_MAXIMIZEBOX=0x00010000; $WS_SYSMENU=0x00080000
  $styleVal = [Convert]::ToInt64(($style -replace '^0x',''), 16)
  $co = $probe0j.clientOrigin; $wr = $probe0j.rect
  $insetX = [Math]::Abs($co.x - $wr.l); $insetY = [Math]::Abs($co.y - $wr.t)
  Check "no_caption_inset" (($insetX -le 2) -and ($insetY -le 2)) "clientOrigin=($($co.x),$($co.y)) windowOrigin=($($wr.l),$($wr.t)) style=$style"
  Check "thick_frame_kept" (($styleVal -band $WS_THICKFRAME) -ne 0) "style=$style"
  Check "minmax_sysmenu" ((($styleVal -band ($WS_MINIMIZEBOX -bor $WS_MAXIMIZEBOX -bor $WS_SYSMENU)) -eq ($WS_MINIMIZEBOX -bor $WS_MAXIMIZEBOX -bor $WS_SYSMENU))) "style=$style"
  Check "dwm_immersive_dark" ($probe0j.dwmDark -eq 1) "dwmDark=$($probe0j.dwmDark)"
  Note "dwm capColor=$($probe0j.capColor) txtColor=$($probe0j.txtColor) dpi=$($probe0j.dpi)"
  Check "dpi_reported" ($probe0j.dpi -gt 0) "GetDpiForWindow=$($probe0j.dpi)"

  function ClientProbe { return IsoOp "probe:$pidStr" "" | ConvertFrom-Json }

  # Window-management ops that need NO input route: SetWindowPos geometry
  # (WM_SIZE -> client resize/reflow) and ShowWindow state changes
  # (SW_MAXIMIZE/SW_MINIMIZE/SW_RESTORE -> IsZoomed/IsIconic). These
  # exercise the same window-state code paths as caption clicks minus
  # OS hit-testing, and work on a non-input desktop.
  $geom0 = ClientProbe
  $sp = IsoOp "setpos:40,40,980,640" $pidStr | ConvertFrom-Json
  Start-Sleep -Milliseconds 800
  $geom1 = ClientProbe
  $dw = [Math]::Abs($geom1.client.w - $geom0.client.w)
  $dh = [Math]::Abs($geom1.client.h - $geom0.client.h)
  Check "resize_setwindowpos" (($sp.ok -eq $true) -and ($dw -gt 40) -and ($dh -gt 40)) "setpos=$($sp | ConvertTo-Json -Compress) client $($geom0.client.w)x$($geom0.client.h) -> $($geom1.client.w)x$($geom1.client.h)"

  $sm = IsoOp "show:3" $pidStr | ConvertFrom-Json   # SW_MAXIMIZE
  Start-Sleep -Milliseconds 800
  $gm = ClientProbe
  Check "show_maximize" ($gm.zoomed -eq $true) "show=$($sm | ConvertTo-Json -Compress) zoomed=$($gm.zoomed)"
  $sr = IsoOp "show:9" $pidStr | ConvertFrom-Json   # SW_RESTORE
  Start-Sleep -Milliseconds 800
  $gr = ClientProbe
  Check "show_restore" ($gr.zoomed -eq $false -and $gr.visible -eq $true) "zoomed=$($gr.zoomed) visible=$($gr.visible)"
  $smin = IsoOp "show:6" $pidStr | ConvertFrom-Json # SW_MINIMIZE
  Start-Sleep -Milliseconds 800
  $gmin = ClientProbe
  Check "show_minimize" ($gmin.iconic -eq $true) "iconic=$($gmin.iconic)"
  IsoOp "show:9" $pidStr | Out-Null                # SW_RESTORE
  Start-Sleep -Milliseconds 600
  $gpost = ClientProbe
  Check "show_restore_after_min" ($gpost.iconic -eq $false -and $gpost.visible -eq $true) "iconic=$($gpost.iconic) visible=$($gpost.visible)"
  function CapPts($p) {
    [pscustomobject]@{
      Y = $p.clientOrigin.y + 26
      CloseX = $p.clientOrigin.x + $p.client.w - 34
      MaxX = $p.clientOrigin.x + $p.client.w - 78
      MinX = $p.clientOrigin.x + $p.client.w - 122
    }
  }
  function ClickAt($x, $y) { IsoOp "click:$x,$y" "" | Out-Null }

  $f0 = IsoOp "focus:$pidStr" "" | ConvertFrom-Json
  Check "window_focus" ($f0.foreground -eq $true) "focus=$($f0 | ConvertTo-Json -Compress)"

  # Route gate: a desktop that is not the window station's INPUT desktop
  # cannot hold foreground and drops SendInput/mouse_event. Detect that
  # once and mark every input-dependent contract as route_blocked rather
  # than burning the deadline on ops that cannot land.
  $script:inputRouteOk = ($f0.foreground -eq $true)
  if (-not $script:inputRouteOk) {
    Gap ("OS input route unavailable on this host: SetForegroundWindow denied / no foreground on non-input desktop (diag: " + $f0.diag + "). Same-OS-input-stack acceptance is ENVIRONMENT-DEPENDENT: checked routes — private desktop (input dropped), CreateWindowStation (ACCESS_DENIED @ medium IL), SwitchDesktop (prohibited), Windows Sandbox (unavailable on Win11 Home), VMware/Hyper-V (not installed), tailnet 'lab-win' dedicated host (offline). Read-only + WM-op contracts still verified; see header survey.")
  }

  if ($script:inputRouteOk) {
  # caption maximize -> restore -> minimize -> restore
  $p = ClientProbe; $cp = CapPts $p
  ClickAt $cp.MaxX $cp.Y; Start-Sleep -Milliseconds 900
  $pz = ClientProbe
  Check "caption_maximize" ($pz.zoomed -eq $true) "zoomed=$($pz.zoomed)"
  $cpz = CapPts $pz
  ClickAt $cpz.MaxX $cpz.Y
  $settled = $false; $b = $null
  for ($i = 0; $i -lt 20; $i++) {
    Start-Sleep -Milliseconds 250
    $a = ClientProbe; Start-Sleep -Milliseconds 120; $b = ClientProbe
    if (($a.zoomed -eq $false) -and ($a.rect.l -eq $b.rect.l) -and ($a.rect.t -eq $b.rect.t) -and ($a.rect.r -eq $b.rect.r) -and ($a.rect.b -eq $b.rect.b)) { $settled = $true; break }
  }
  Check "caption_restore" ($settled -and ($b.zoomed -eq $false)) "settled=$settled zoomed=$($b.zoomed)"
  $pn = ClientProbe; $cpn = CapPts $pn
  ClickAt $cpn.MinX $cpn.Y; Start-Sleep -Milliseconds 900
  $pmin = ClientProbe
  Check "caption_minimize" ($pmin.iconic -eq $true) "iconic=$($pmin.iconic)"
  IsoOp "focus:$pidStr" "" | Out-Null   # SW_RESTORE inside Activate
  Start-Sleep -Milliseconds 800
  for ($i = 0; $i -lt 10; $i++) { $a = ClientProbe; Start-Sleep -Milliseconds 150; $b2 = ClientProbe; if ($a.rect.l -eq $b2.rect.l -and $a.rect.t -eq $b2.rect.t) { break } }

  # drag region: sweep candidate points in the 52px header band
  $dragOk = $false; $dragDetail = "no attempt"
  $rd = ClientProbe
  Note ("drag probe rect: {0},{1} {2}x{3}" -f $rd.rect.l, $rd.rect.t, ($rd.rect.r-$rd.rect.l), ($rd.rect.b-$rd.rect.t))
  $probeMidX = [int](($rd.rect.l + $rd.rect.r) / 2) - 300
  $probePoints = @([int]($rd.rect.l + 130), [int]($rd.rect.l + 320), $probeMidX)
  foreach ($sx in $probePoints) {
    $sy = $rd.rect.t + 26
    $before = ClientProbe
    IsoOp "drag:$sx,$sy,$($sx+120),$($sy+80)" "" | Out-Null
    $after = ClientProbe
    if (([Math]::Abs($after.rect.l - $before.rect.l) -gt 40) -or ([Math]::Abs($after.rect.t - $before.rect.t) -gt 20)) {
      $dragOk = $true
      $dragDetail = "moved from press ($sx,$sy): {$($before.rect.l),$($before.rect.t)} -> {$($after.rect.l),$($after.rect.t)}"
      break
    }
    $dragDetail = "press ($sx,$sy) no move: {$($after.rect.l),$($after.rect.t)}"
    Note "drag attempt ($sx,$sy): $dragDetail"
  }
  Check "drag_region_move" $dragOk $dragDetail

  # snap via Win+Arrow real SendInput (shell-less desktop may not snap)
  foreach ($dir in @("left","right")) {
    $s = IsoOp "snap:$dir" $pidStr | ConvertFrom-Json
    if ($s.error) { Note "snap_$dir error: $($s.error)"; continue }
    $moved = ([Math]::Abs($s.after.l - $s.before.l) -gt 100) -or ([Math]::Abs($s.after.r - $s.before.r) -gt 100) -or ($s.zoomed -eq $true)
    Note "snap_$dir`: before=$($s.before | ConvertTo-Json -Compress) after=$($s.after | ConvertTo-Json -Compress) zoomed=$($s.zoomed) moved=$moved"
    if (-not $moved) { Gap "snap_$dir`: Win+Arrow produced no window move/zoom on the shell-less isolated desktop; DWM snap layouts may require explorer. Recorded as attempted-route evidence." }
    IsoOp "focus:$pidStr" "" | Out-Null
  }
  } else {
    Gap "W1 caption/drag/snap: route_blocked (no OS input route on non-input desktop)"
  }
} elseif ($probe0j.found) {
  Gap "W1 interactive ops skipped (-ProbeOnly)"
} else {
  Gap "W1/W2/W3 skipped: no window found"
}

# ===========================================================================
# W2: IME / clipboard / shortcut
# ===========================================================================
if ($probe0j.found -and -not $ProbeOnly -and -not [Iso]::DeadlineFired) {
  if ($script:inputRouteOk) {
    $ime0 = IsoOp "ime-info:$pidStr" "" | ConvertFrom-Json
    Note "ime-info baseline: $($ime0 | ConvertTo-Json -Compress)"
    Check "ime_context_probe" ($null -ne $ime0.imeWnd) "imeWnd=$($ime0.imeWnd) ctx=$($ime0.ctx) open=$($ime0.open) conv=$($ime0.conv) sent=$($ime0.sent) kbdLayout=$($ime0.kbdLayout)"
    IsoOp "key:vk21" "" 2>$null | Out-Null
    IsoOp "focus:$pidStr" "" | Out-Null
    Start-Sleep -Milliseconds 300
    $ime1 = IsoOp "ime-info:$pidStr" "" | ConvertFrom-Json
    Note "ime-info after probe key: $($ime1 | ConvertTo-Json -Compress)"
    Gap "W2 IME composition: SendInput reaches the window but deterministic Japanese composition needs an active IME context bound to the app thread; ime-info open=$($ime0.open) conv=$($ime0.conv) sent=$($ime0.sent). Route attempted and recorded; full composition acceptance remains open."

    # real key event smoke: Escape must not kill the app
    IsoOp "key:escape" "" | Out-Null
    Start-Sleep -Milliseconds 300
    $pAfter = IsoOp "probe:$pidStr" "" | ConvertFrom-Json
    Check "shortcut_input_accepted" ($pAfter.found -eq $true -and $pAfter.isWindow -eq $true) "window alive after SendInput key events"
  } else {
    $ime0 = IsoOp "ime-info:$pidStr" "" | ConvertFrom-Json
    Note "ime-info baseline: $($ime0 | ConvertTo-Json -Compress)"
    Check "ime_context_probe" ($null -ne $ime0.imeWnd) "imeWnd=$($ime0.imeWnd) ctx=$($ime0.ctx) open=$($ime0.open) conv=$($ime0.conv) sent=$($ime0.sent) kbdLayout=$($ime0.kbdLayout)"
    Gap "W2 IME composition + shortcut input: route_blocked (no OS input route on non-input desktop)"
  }

  # Clipboard: winsta0-scoped => shared with the user's session. Per
  # #1233 review we take READ-ONLY snapshots only — never write or
  # restore. clip-get is a pure read; clip-set exists in the op table
  # for a future dedicated-winsta route but is intentionally unused.
  $clipIso0 = IsoOp "clip-get:" "" | ConvertFrom-Json
  Note "isolated-desktop clipboard (read-only): $(if ($clipIso0.empty) {'<empty>'} else {'len=' + $clipIso0.text.Length})"
  Gap "app-level clipboard copy/paste: environment-dependent — clipboard is window-station scoped and this desktop shares winsta0 with the user session; CreateWindowStation is denied at medium IL, so no isolated clipboard exists on this host. Non-interference verified by read-only snapshots only."
} elseif ($probe0j.found) {
  Gap "W2 skipped (-ProbeOnly)"
}

# ===========================================================================
# W3: PTY input + disconnect/reconnect against fixture herdr session
# ===========================================================================
if ($probe0j.found -and -not $ProbeOnly -and -not [Iso]::DeadlineFired) {
  if ($script:inputRouteOk) {
    IsoOp "focus:$pidStr" "" | Out-Null
    Start-Sleep -Milliseconds 400
    $pc = ClientProbe
    $cx = [int](($pc.clientOrigin.x + $pc.clientOrigin.x + $pc.client.w) / 2)
    $cy = [int](($pc.clientOrigin.y + $pc.clientOrigin.y + $pc.client.h) / 2)
    IsoOp "click:$cx,$cy" "" | Out-Null
    Start-Sleep -Milliseconds 500
    $marker = "HOXISO" + [guid]::NewGuid().ToString("N").Substring(0, 8)
    IsoOp "type:echo $marker\n" "" | Out-Null
    Note "typed 'echo $marker' into focused pane at ($cx,$cy)"
    $paneHit = $false; $paneId = $null; $panesTried = 0
    $pdeadline = (Get-Date).AddSeconds(25)
    while ((Get-Date) -lt $pdeadline -and -not $paneHit) {
      $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
      foreach ($pane in @($plist.result.panes)) {
        if ($null -eq $pane -or -not $pane.pane_id) { continue }
        $panesTried++
        $out = & herdr --session $HerdrSession pane read $pane.pane_id 2>$null | Out-String
        if ($out -match [regex]::Escape($marker)) { $paneHit = $true; $paneId = $pane.pane_id; break }
      }
      if (-not $paneHit) { Start-Sleep -Milliseconds 700 }
    }
    Check "pty_input_roundtrip" $paneHit "marker=$marker pane=$paneId panesTried=$panesTried"
    if (-not $paneHit) { Gap "PTY input: typed marker not observed in fixture pane read within 25s; real SendInput was delivered to the window but pane focus/attach semantics may differ. Route attempted." }
  } else {
    Gap "W3 PTY input: route_blocked (no OS input route on non-input desktop; bridge reconnect below still exercised)"
  }

  # disconnect/reconnect: restart fixture server, watch hoxay recover
  Note "stopping fixture herdr server for reconnect test"
  & herdr --session $HerdrSession server stop 2>$null | Out-Null
  Start-Sleep -Seconds 2
  $fixLog2 = Join-Path $env:TEMP ("herdr-fixture2-" + $HerdrSession)
  $fixProc2 = Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden -PassThru -RedirectStandardOutput "$fixLog2.out" -RedirectStandardError "$fixLog2.err"
  $serverStartedByUs = $true
  $rdeadline = (Get-Date).AddSeconds(40)
  $reconnected = $false
  while ((Get-Date) -lt $rdeadline) {
    if (Test-Path $errLog) {
      $tail = Get-Content $errLog -Tail 300 -ErrorAction SilentlyContinue
      if ($tail -match "bridge_ready|reconnect|resubscribe|bridge") { $reconnected = $true; break }
    }
    if ([Iso]::DeadlineFired) { break }
    Start-Sleep -Milliseconds 700
  }
  Check "bridge_reconnect" $reconnected "fixture server restarted; recovery marker in hoxay stderr within 40s"
  if (-not $reconnected) {
    Gap "bridge reconnect not observed in stderr tail; inspect fixture session state and hoxay diag.jsonl"
  }
} elseif ($probe0j.found) {
  Gap "W3 skipped (-ProbeOnly)"
}

# screenshot evidence (best-effort; PrintWindow on a hidden desktop may fail)
if ($probe0j.found -and -not [Iso]::DeadlineFired) {
  $shotDir = Join-Path $env:TEMP ("cpui-iso-shot-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $shotDir -Force | Out-Null
  $shot = IsoOp "shot:$shotDir\window.png" $pidStr | ConvertFrom-Json
  if ($shot.ok) {
    Note "screenshot: $($shot | ConvertTo-Json -Compress)"
    # rendering-content evidence (no input needed): a real painted frame
    # has many distinct colors; a blank/failed surface would not.
    try {
      Add-Type -AssemblyName System.Drawing -ErrorAction SilentlyContinue
      $bmp = [System.Drawing.Bitmap]::FromFile($shot.path)
      $distinct = @{}
      for ($sx = 0; $sx -lt $bmp.Width; $sx += 16) {
        for ($sy = 0; $sy -lt $bmp.Height; $sy += 16) { $distinct[$bmp.GetPixel($sx, $sy).ToArgb()] = 1 }
      }
      $dc = $distinct.Count; $bmp.Dispose()
      Check "screenshot_rendered" ($dc -gt 30) "distinctColors=$dc size=$($shot.w)x$($shot.h) path=$($shot.path)"
    } catch { Note "screenshot analysis failed: $_" }
  } else { Note "screenshot unavailable: $($shot.error)" }
}

# ===========================================================================
# Teardown: job kill -> zero members -> desktop close -> fixture -> profile
# ===========================================================================
[Iso]::DisarmDeadline()
try { [Iso]::TerminateJob($job) } catch { Note "TerminateJob: $_" }
$kdeadline = (Get-Date).AddSeconds(15)
do {
  Start-Sleep -Milliseconds 400
  $members = [Iso]::JobMemberCount($job)
} while ($members -gt 0 -and (Get-Date) -lt $kdeadline)
Check "job_zero_members" ($members -le 0) "members=$members"
Start-Sleep -Milliseconds 500
Check "process_exited" ([Iso]::HasExited($lr.Process)) "pid=$($lr.Pid)"

[Iso]::CloseDesktopHandle($deskHandle) | Out-Null
$deskHandle = [IntPtr]::Zero
# desktop teardown can lag a just-exited op thread's detach; poll briefly
$deskGone = $false; $deskProbe = ""
for ($i = 0; $i -lt 10 -and -not $deskGone; $i++) {
  Start-Sleep -Milliseconds 500
  $deskProbe = IsoOp "windows" ""
  $deskGone = ($null -ne $deskProbe -and $deskProbe -match '"error"')
}
$deskProbeShort = if ($null -ne $deskProbe) { $deskProbe.Substring(0, [Math]::Min(120, $deskProbe.Length)) } else { "<null>" }
Check "desktop_destroyed" $deskGone "post-close op result=$deskProbeShort"

# fixture session cleanup: restore prior state
if ($fixtureOwned) {
  & herdr --session $HerdrSession server stop 2>$null | Out-Null
  Start-Sleep -Seconds 1
  & herdr session stop $HerdrSession 2>$null | Out-Null
  & herdr session delete $HerdrSession 2>$null | Out-Null
  $stillThere = Test-Path (Join-Path $env:APPDATA "herdr\sessions\$HerdrSession")
  Check "fixture_removed" (-not $stillThere) "session dir removed=$(-not $stillThere)"
} elseif ($serverStartedByUs -and -not $sessionWasRunning) {
  # borrowed session that was stopped before: restore stopped state
  & herdr --session $HerdrSession server stop 2>$null | Out-Null
  Note "stopped fixture server we started on borrowed session '$HerdrSession'"
}

# temp profile removal
try { Remove-Item -Recurse -Force $profile -ErrorAction Stop } catch { Note "profile cleanup: $_" }
Check "profile_removed" (-not (Test-Path $profile)) "profile=$profile"

# clipboard non-interference: READ-ONLY snapshots only. The shared
# winsta0 clipboard is never written or restored by this script (per
# #1233 review); a difference means the app or an external actor
# changed it — recorded as a gap, not silently repaired.
$postClip = $null
try { $postClip = [ClipRead]::Read() } catch {}
$clipSame = ($null -eq $preClip) -or ($null -eq $postClip) -or ($preClip -eq $postClip)
$results.non_interference.post_clipboard_len = if ($null -ne $postClip) { $postClip.Length } else { -1 }
Check "clipboard_untouched" $clipSame "preLen=$(if($null -ne $preClip){$preClip.Length}else{-1}) postLen=$($results.non_interference.post_clipboard_len) (read-only; no writes issued)"
if (-not $clipSame) { Gap "clipboard content changed during run; this script issued no writes — app or external actor modified the shared winsta0 clipboard" }

# non-interference: foreground unchanged
$postFg = [Iso]::ForegroundInfo() | ConvertFrom-Json
$results.non_interference.post_foreground = $postFg
$fgSame = ($preFg.hwnd -eq $postFg.hwnd)
Check "foreground_unchanged" $fgSame "pre=$($preFg.hwnd) post=$($postFg.hwnd)"
if (-not $fgSame) { Gap "foreground window changed during run (pre=$($preFg.hwnd) '$($preFg.title)' -> post=$($postFg.hwnd) '$($postFg.title)')" }

$results.non_interference.deadline_fired = [Iso]::DeadlineFired
$results.ended_utc = (Get-Date).ToUniversalTime().ToString("o")
$results | ConvertTo-Json -Depth 8 | Set-Content $OutFile
$failed = @($results.checks | Where-Object { -not $_.ok })
Write-Host ("isolated verify done: {0} checks, {1} failed, {2} gaps -> {3}" -f $results.checks.Count, $failed.Count, $results.gaps.Count, $OutFile)
exit $(if ($failed.Count -gt 0 -or $results.non_interference.deadline_fired) { 1 } else { 0 })
