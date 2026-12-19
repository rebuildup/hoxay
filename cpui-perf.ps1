# cpui-perf.ps1 — A/B terminal-repaint perf probe for hoxay CPUI (#1234/#1236).
#
# Launches a candidate hoxay-cpui binary on a private Win32 desktop against
# an isolated fixture herdr session whose pane streams sustained output,
# then measures process CPU and forensics diag.jsonl counters over a fixed
# window. Non-interfering: no foreground, no clipboard writes, no input to
# the user's session; full teardown (job kill, desktop close, fixture
# session removal, profile removal).
#
#   powershell -File cpui-perf.ps1 -ExePath <hoxay.exe|hoxay-cpui.exe> \
#       [-HerdrSession NAME] [-WarmupSec 25] [-MeasureSec 60] [-OutFile path]
param(
  [Parameter(Mandatory=$true)][string]$ExePath,
  [string]$HerdrSession = "",
  [int]$WarmupSec = 25,
  [int]$MeasureSec = 60,
  [string]$OutFile = "",
  [int]$DeadlineSeconds = 600,
  [switch]$NoOutput,
  [int]$Panes = 1
)
$ErrorActionPreference = 'Stop'

function Note([string]$m) { Write-Host "[perf] $m" }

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

# ---------------------------------------------------------------------------
# Fixture herdr session (same isolation contract as cpui-isolated.ps1)
# ---------------------------------------------------------------------------
$owned = $false
if (-not $HerdrSession) {
  $HerdrSession = "hoxperf" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $owned = $true
}
$sockDir = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession"
$sockPath = Join-Path $sockDir "herdr.sock"
$wasRunning = Test-Path $sockPath
if (-not $wasRunning) {
  Note "starting fixture herdr session '$HerdrSession'"
  $fixLog = Join-Path $env:TEMP ("herdr-perf-" + $HerdrSession)
  Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
    -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" | Out-Null
  $dl = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $dl -and -not (Test-Path $sockPath)) { Start-Sleep -Milliseconds 400 }
}
if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }

$ws = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
if (@($ws.result.workspaces).Count -eq 0) {
  & herdr --session $HerdrSession workspace create --label perf | Out-Null
  Start-Sleep -Milliseconds 800
}
# pane list can race session init on a fresh fixture — retry briefly
$paneId = $null
$plistDeadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $plistDeadline -and -not $paneId) {
  $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  $paneId = @($plist.result.panes)[0].pane_id
  if (-not $paneId) { Start-Sleep -Milliseconds 700 }
}
if (-not $paneId) { throw "no fixture pane in session $HerdrSession" }

# Optional multi-pane canvas: split the root pane so several terminal
# surfaces mount at once (closer to the live 6-pane repaint load).
$paneIds = @($paneId)
if ($Panes -gt 1) {
  for ($i = 1; $i -lt $Panes; $i++) {
    $sp = & herdr --session $HerdrSession pane split $paneId --direction right 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
    $newId = $null
    if ($sp -and $sp.result) { $newId = $sp.result.pane.pane_id; if (-not $newId) { $newId = $sp.result.pane_id } }
    if (-not $newId) { Note "pane split $i failed; continuing with $($paneIds.Count) panes"; break }
    $paneIds += $newId
    Start-Sleep -Milliseconds 400
  }
}
Note "fixture session=$HerdrSession panes=$($paneIds -join ',') owned=$owned"

# Clear the panes and start a sustained output stream before launch so the
# attach/paint path is hot for the whole measurement window. -NoOutput
# leaves the panes at the shell prompt for an idle baseline.
foreach ($pid_ in $paneIds) {
  & herdr --session $HerdrSession pane send-keys $pid_ C-c 2>$null | Out-Null
}
Start-Sleep -Milliseconds 500
if (-not $NoOutput) {
  foreach ($pid_ in $paneIds) {
    & herdr --session $HerdrSession pane run $pid_ 'while ($true) { 1..2000 }' 2>$null | Out-Null
  }
  Start-Sleep -Seconds 2
}

# ---------------------------------------------------------------------------
# Isolated desktop + launch
# ---------------------------------------------------------------------------
$deskName = "hoxay-perf-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
$deskHandle = [Iso]::CreateDesktopNamed($deskName)
if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop failed" }
Note "desktop winsta0\$deskName"

$profile = Join-Path $env:TEMP ("cpui-perf-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $profile -Force | Out-Null
$outLog = Join-Path $profile "stdout.log"
$errLog = Join-Path $profile "stderr.log"
$envOverrides = @{
  "HERDR_T3_CONFIG_DIR" = "$profile\config"
  "HERDR_SOCKET"       = $sockPath
}
$exe = (Resolve-Path $ExePath).Path
$lr = [Iso]::LaunchOnDesktop($exe, $deskName, $envOverrides, $outLog, $errLog)
$job = $null
try {
  if ($null -eq $lr -or $lr.Error) { throw "launch failed: $(if ($null -eq $lr) {'Iso unavailable'} else {$lr.Error})" }
  Note "launched pid=$($lr.Pid) exe=$exe"
  $job = [Iso]::CreateKillJob()
  [Iso]::AssignToJob($job, $lr.Process) | Out-Null
  [Iso]::ArmDeadline($job, $DeadlineSeconds)

  # settle: let attach + first paints land before the measurement window
  Start-Sleep -Seconds $WarmupSec
  if ([Iso]::HasExited($lr.Process)) { throw "process exited during warmup; see $errLog" }

  # visual proof the terminal surface is actually painting streamed output
  $shotDir = if ($OutFile) { Split-Path $OutFile -Parent } else { $env:TEMP }
  if (-not $shotDir) { $shotDir = $env:TEMP }
  $shotPath = Join-Path $shotDir ("cpui-perf-" + [guid]::NewGuid().ToString("N").Substring(0, 8) + ".png")
  $shotInfo = $null
  try {
    $shotJson = [Iso]::RunOnDesktop($deskName, "shot:$shotPath", "$($lr.Pid)")
    $shotInfo = $shotJson | ConvertFrom-Json
    if ($shotInfo.ok -and (Test-Path $shotPath)) {
      try {
        Add-Type -AssemblyName System.Drawing -ErrorAction SilentlyContinue
        $bmp = [System.Drawing.Bitmap]::FromFile($shotPath)
        $distinct = @{}
        for ($sx = 0; $sx -lt $bmp.Width; $sx += 16) {
          for ($sy = 0; $sy -lt $bmp.Height; $sy += 16) { $distinct[$bmp.GetPixel($sx, $sy).ToArgb()] = 1 }
        }
        $shotInfo | Add-Member -NotePropertyName distinctColors -NotePropertyValue $distinct.Count -Force
        $bmp.Dispose()
      } catch {}
    }
  } catch { $shotInfo = @{ error = "$_" } }

  $diagPath = Join-Path $profile "config\logs\diag.jsonl"
  $procId = $lr.Pid
  $cpu0 = (Get-Process -Id $procId).TotalProcessorTime.TotalSeconds
  $t0 = Get-Date
  $samples = @()
  $prevCpu = $cpu0
  while (((Get-Date) - $t0).TotalSeconds -lt $MeasureSec) {
    Start-Sleep -Seconds 5
    $p = Get-Process -Id $procId -ErrorAction SilentlyContinue
    if (-not $p) { break }
    $cpu = $p.TotalProcessorTime.TotalSeconds
    $el = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
    $samples += [pscustomobject]@{ t = $el; cpuDelta5s = [math]::Round($cpu - $prevCpu, 2) }
    $prevCpu = $cpu
  }
  $wall = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
  $cpuEnd = (Get-Process -Id $procId -ErrorAction SilentlyContinue)
  $cpuTotal = if ($cpuEnd) { [math]::Round($cpuEnd.TotalProcessorTime.TotalSeconds - $cpu0, 2) } else { $null }

  # forensics dump counters (last line = latest stall/manual dump)
  $diag = $null
  if (Test-Path $diagPath) {
    $lines = Get-Content $diagPath -ErrorAction SilentlyContinue
    $last = $lines | Where-Object { $_.Trim() } | Select-Object -Last 1
    if ($last) { try { $diag = $last | ConvertFrom-Json } catch {} }
  }
  $term = $null; $frame = $null
  if ($diag) {
    $term = $diag.terminals
    $frame = $diag.frame
  }
  $textOps = 0; $mountKeys = @()
  if ($term -and $term.mounts) {
    foreach ($prop in $term.mounts.PSObject.Properties) {
      $mountKeys += $prop.Name
      $textOps += [int64]$prop.Value.textOpsPainted
    }
  }

  $result = [ordered]@{
    exe            = $exe
    herdr_session  = $HerdrSession
    pane           = ($paneIds -join ',')
    paneCount      = $paneIds.Count
    desktop        = "winsta0\$deskName"
    warmupSec      = $WarmupSec
    measureSec     = $MeasureSec
    noOutput       = [bool]$NoOutput
    wallSec        = $wall
    cpuSeconds     = $cpuTotal
    cpuPctOneCore  = if ($null -ne $cpuTotal -and $wall -gt 0) { [math]::Round($cpuTotal / $wall * 100, 1) } else { $null }
    cpuSamples     = $samples
    processAlive   = [bool]$cpuEnd
    diagPath       = $diagPath
    diagDumps      = if (Test-Path $diagPath) { @(Get-Content $diagPath | Where-Object { $_.Trim() }).Count } else { 0 }
    paintCalls     = if ($term) { $term.paintCalls } else { $null }
    mountCount     = if ($term) { $term.mountCount } else { $null }
    textOpsPainted = $textOps
    mountKeys      = $mountKeys
    renders        = if ($frame) { $frame.renders } else { $null }
    lastRenderLatencyMs = if ($frame) { $frame.lastRenderLatencyMs } else { $null }
    appIdentity    = if ($diag -and $diag.app) { $diag.app | ConvertTo-Json -Compress } else { $null }
    screenshot     = $shotInfo
    stderrTail     = if (Test-Path $errLog) { (Get-Content $errLog -Tail 5 -ErrorAction SilentlyContinue) -join " | " } else { "" }
  }
  if ($OutFile) { $result | ConvertTo-Json -Depth 8 | Set-Content $OutFile }
  # preserve diagnostics before profile teardown removes them
  if ($OutFile) {
    $keepDir = Split-Path $OutFile -Parent
    if ($keepDir) {
      if (Test-Path $errLog) { Copy-Item $errLog (Join-Path $keepDir "$(Split-Path $OutFile -Leaf).stderr.log") -Force }
      if (Test-Path $diagPath) { Copy-Item $diagPath (Join-Path $keepDir "$(Split-Path $OutFile -Leaf).diag.jsonl") -Force }
    }
  }
  $result | ConvertTo-Json -Depth 8
} finally {
  if ($job) { try { [Iso]::TerminateJob($job) } catch {} }
  try { [Iso]::DisarmDeadline() } catch {}
  try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch {}
  try { Remove-Item -Recurse -Force $profile -ErrorAction SilentlyContinue } catch {}
  if ($owned -and $HerdrSession) {
    try { & herdr --session $HerdrSession server stop 2>$null | Out-Null } catch {}
    try { & herdr session stop $HerdrSession 2>$null | Out-Null } catch {}
    try { & herdr session delete $HerdrSession 2>$null | Out-Null } catch {}
    Note "fixture session $HerdrSession cleanup attempted"
  } elseif ($wasRunning) {
    # borrowed session: leave server running, only note it
    Note "borrowed session $HerdrSession left running"
  }
}
