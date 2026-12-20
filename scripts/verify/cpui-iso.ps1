# cpui-iso.ps1 — shared Win32 isolated-desktop helpers for the
# CPUI verify scripts (cpui-isolated.ps1, cpui-perf.ps1).
#
# Dot-sourced, not executed directly. Defines the [Iso] static class:
# private desktops, CreateProcess launch with lpDesktop + env overrides,
# Job Object containment/deadline, and desktop-attached op dispatch
# (windows/probe/click/drag/key/type/snap/focus/ime-info/setpos/show/shot/client-shot).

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
  const uint EXTENDED_STARTUPINFO_PRESENT = 0x00080000;
  const uint CREATE_NO_WINDOW = 0x08000000;
  const int PROC_THREAD_ATTRIBUTE_JOB_LIST = 0x0002000D;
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
  struct STARTUPINFOEX { public STARTUPINFO StartupInfo; public IntPtr AttributeList; }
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
  [DllImport("user32.dll", SetLastError = true)] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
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
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr attribute, IntPtr value, IntPtr size, IntPtr previous, IntPtr returned);
  [DllImport("kernel32.dll")] static extern void DeleteProcThreadAttributeList(IntPtr list);
  [DllImport("kernel32.dll", EntryPoint = "CreateProcessW", SetLastError = true, CharSet = CharSet.Unicode)]
  static extern bool CreateProcessWithJob(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inh, uint flags, IntPtr env, string dir, ref STARTUPINFOEX si, out PROCESS_INFORMATION pi);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr h, out uint c);
  [DllImport("kernel32.dll", SetLastError = true)] static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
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
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool IsProcessInJob(IntPtr proc, IntPtr job, out bool result);
  [DllImport("kernel32.dll")] static extern bool TerminateJobObject(IntPtr h, uint c);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool QueryInformationJobObject(IntPtr h, int c, IntPtr i, uint l, out uint r);

  public static volatile bool DeadlineFired;
  static Timer _deadlineTimer;
  static readonly object DeadlineLock = new object();
  static long DeadlineGeneration;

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
    return LaunchProcess(exe, new string[0], deskName, env, stdoutPath, stderrPath, IntPtr.Zero, 0);
  }

  public static LaunchResult LaunchOnDesktopInJob(string exe, string deskName, System.Collections.IDictionary env, string stdoutPath, string stderrPath, IntPtr job) {
    if (job == IntPtr.Zero) throw new ArgumentException("A job is required.", "job");
    return LaunchProcess(exe, new string[0], deskName, env, stdoutPath, stderrPath, job, 0);
  }

  public static LaunchResult LaunchConsoleInJob(string exe, System.Collections.IDictionary env, string stdoutPath, string stderrPath, IntPtr job) {
    return LaunchConsoleInJob(exe, new string[0], env, stdoutPath, stderrPath, job);
  }

  public static LaunchResult LaunchConsoleInJob(string exe, string[] args, System.Collections.IDictionary env, string stdoutPath, string stderrPath, IntPtr job) {
    if (job == IntPtr.Zero) throw new ArgumentException("A job is required.", "job");
    return LaunchProcess(exe, args, null, env, stdoutPath, stderrPath, job, CREATE_NO_WINDOW);
  }

  static string QuoteArgument(string arg) {
    if (arg.IndexOf('\0') >= 0) throw new ArgumentException("An argument contains a NUL character.");
    // Within quotes, double backslashes that precede a literal or closing quote.
    var quoted = new StringBuilder("\"");
    int slashes = 0;
    foreach (char ch in arg) {
      if (ch == '\\') { slashes++; continue; }
      quoted.Append('\\', ch == '"' ? 2 * slashes + 1 : slashes);
      quoted.Append(ch);
      slashes = 0;
    }
    return quoted.Append('\\', 2 * slashes).Append('"').ToString();
  }

  static LaunchResult LaunchProcess(string exe, string[] args, string deskName, System.Collections.IDictionary env, string stdoutPath, string stderrPath, IntPtr job, uint flags) {
    var r = new LaunchResult();
    IntPtr deskStr = IntPtr.Zero, envBlock = IntPtr.Zero, nulH = IntPtr.Zero, outH = IntPtr.Zero, errH = IntPtr.Zero;
    try {
      envBlock = BuildEnvBlock(env);
      nulH = OpenDevice("NUL", GENERIC_READ | GENERIC_WRITE);
      outH = OpenLogFile(stdoutPath);
      errH = OpenLogFile(stderrPath);
      if (deskName != null) deskStr = Marshal.StringToHGlobalUni("winsta0\\" + deskName);
      var si = new STARTUPINFO();
      si.cb = Marshal.SizeOf<STARTUPINFO>();
      si.lpDesktop = deskStr;
      si.dwFlags = (int)(STARTF_USESHOWWINDOW | STARTF_USESTDHANDLES);
      si.wShowWindow = 1;
      si.hStdInput = nulH; si.hStdOutput = outH; si.hStdError = errH;
      PROCESS_INFORMATION pi;
      string cmd = QuoteArgument(exe) + " " + string.Join(" ", Array.ConvertAll(args, QuoteArgument));
      if (job != IntPtr.Zero) {
        pi = CreateProcessInJob(exe, cmd, envBlock, si, job, flags);
      } else {
        bool ok = CreateProcessW(exe, cmd, IntPtr.Zero, IntPtr.Zero, true,
          CREATE_UNICODE_ENVIRONMENT, envBlock, null, ref si, out pi);
        if (!ok) { r.Error = "CreateProcessW err " + Marshal.GetLastWin32Error(); return r; }
      }
      r.Pid = pi.dwProcessId; r.Process = pi.hProcess; r.Thread = pi.hThread;
    } catch (Exception e) { r.Error = e.GetType().Name + ": " + e.Message + " | " + (e.StackTrace ?? "").Split('\n')[0]; }
    finally {
      if (deskStr != IntPtr.Zero) Marshal.FreeHGlobal(deskStr);
      if (envBlock != IntPtr.Zero) Marshal.FreeHGlobal(envBlock);
      foreach (var h in new[] { nulH, outH, errH }) if (h != IntPtr.Zero) CloseHandle(h);
    }
    return r;
  }

  // The job list is applied before the first thread executes.
  static PROCESS_INFORMATION CreateProcessInJob(string exe, string cmd, IntPtr envBlock, STARTUPINFO startup, IntPtr job, uint flags) {
    IntPtr size = IntPtr.Zero;
    InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref size);
    if (size == IntPtr.Zero) throw new Exception("InitializeProcThreadAttributeList size unavailable");
    IntPtr list = Marshal.AllocHGlobal(size);
    IntPtr jobList = IntPtr.Zero;
    bool initialized = false;
    try {
      initialized = InitializeProcThreadAttributeList(list, 1, 0, ref size);
      if (!initialized) throw new Exception("InitializeProcThreadAttributeList err " + Marshal.GetLastWin32Error());
      jobList = Marshal.AllocHGlobal(IntPtr.Size);
      Marshal.WriteIntPtr(jobList, job);
      if (!UpdateProcThreadAttribute(list, 0, new IntPtr(PROC_THREAD_ATTRIBUTE_JOB_LIST), jobList,
          new IntPtr(IntPtr.Size), IntPtr.Zero, IntPtr.Zero)) {
        throw new Exception("UpdateProcThreadAttribute job list err " + Marshal.GetLastWin32Error());
      }
      startup.cb = Marshal.SizeOf<STARTUPINFOEX>();
      var extended = new STARTUPINFOEX { StartupInfo = startup, AttributeList = list };
      PROCESS_INFORMATION process;
      if (!CreateProcessWithJob(exe, new StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, true,
          CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | flags, envBlock, null, ref extended, out process)) {
        throw new Exception("CreateProcessW with job list err " + Marshal.GetLastWin32Error());
      }
      return process;
    } finally {
      if (initialized) DeleteProcThreadAttributeList(list);
      if (jobList != IntPtr.Zero) Marshal.FreeHGlobal(jobList);
      Marshal.FreeHGlobal(list);
    }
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
    if (!ok) {
      int error = Marshal.GetLastWin32Error();
      CloseHandle(job);
      throw new Exception("SetInformationJobObject err " + error);
    }
    return job;
  }
  public static bool CloseNativeHandle(IntPtr handle) { return CloseHandle(handle); }
  public static bool AssignToJob(IntPtr job, IntPtr proc) { return AssignProcessToJobObject(job, proc); }
  public static bool IsJobMember(IntPtr job, IntPtr proc) {
    bool member;
    if (!IsProcessInJob(proc, job, out member)) throw new Exception("IsProcessInJob err " + Marshal.GetLastWin32Error());
    return member;
  }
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
  public static uint WaitForExitCode(IntPtr proc, uint milliseconds) {
    uint wait = WaitForSingleObject(proc, milliseconds);
    if (wait == 258) throw new TimeoutException("Contained process did not exit before its wait deadline.");
    if (wait != 0) throw new Exception("WaitForSingleObject err " + Marshal.GetLastWin32Error());
    uint exitCode;
    if (!GetExitCodeProcess(proc, out exitCode)) throw new Exception("GetExitCodeProcess failed.");
    return exitCode;
  }

  // ---- independent deadline enforcer ----
  public static void ArmDeadline(IntPtr job, int seconds) {
    if (job == IntPtr.Zero || seconds <= 0) throw new ArgumentException("A job and positive deadline are required.");
    lock (DeadlineLock) {
      DeadlineFired = false;
      long generation = ++DeadlineGeneration;
      if (_deadlineTimer != null) _deadlineTimer.Dispose();
      _deadlineTimer = new Timer(_ => {
        lock (DeadlineLock) {
          if (generation != DeadlineGeneration) return;
          DeadlineFired = true;
          TerminateJobObject(job, 1);
        }
      }, null, TimeSpan.FromSeconds(seconds), Timeout.InfiniteTimeSpan);
    }
  }
  public static void DisarmDeadline() {
    lock (DeadlineLock) {
      ++DeadlineGeneration;
      if (_deadlineTimer != null) { _deadlineTimer.Dispose(); _deadlineTimer = null; }
    }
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
      case "client-shot": return OpClientShot(uint.Parse(arg), rest);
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
  static System.Drawing.Bitmap PrintBitmap(IntPtr hwnd, int width, int height) {
    var bitmap = new System.Drawing.Bitmap(width, height);
    try {
      using (var graphics = System.Drawing.Graphics.FromImage(bitmap)) {
        IntPtr hdc = graphics.GetHdc();
        try {
          const uint PW_RENDERFULLCONTENT = 2;
          if (!PrintWindow(hwnd, hdc, PW_RENDERFULLCONTENT)) throw new Exception("PrintWindow failed");
        } finally { graphics.ReleaseHdc(hdc); }
      }
      return bitmap;
    } catch {
      bitmap.Dispose();
      throw;
    }
  }

  static string OpShot(uint pid, string path) {
    IntPtr h = FindWindowByPid(pid);
    if (h == IntPtr.Zero) return "{\"error\":\"no window\"}";
    RECT wr;
    if (!GetWindowRect(h, out wr)) return "{\"error\":\"GetWindowRect failed\"}";
    int w = wr.Right - wr.Left, ht = wr.Bottom - wr.Top;
    if (w <= 0 || ht <= 0) return "{\"error\":\"bad rect\"}";
    using (var bitmap = PrintBitmap(h, w, ht)) {
      bitmap.Save(path, System.Drawing.Imaging.ImageFormat.Png);
    }
    return "{\"ok\":true,\"path\":\"" + J(path) + "\",\"w\":" + w + ",\"h\":" + ht + "}";
  }

  struct ShotBounds {
    public RECT Window;
    public POINT ClientOrigin;
    public int Width, Height;
    public uint Dpi;

    public static ShotBounds Read(IntPtr hwnd, uint pid) {
      uint owner;
      if (GetWindowThreadProcessId(hwnd, out owner) == 0 || owner != pid ||
          !IsWindowVisible(hwnd) || IsIconic(hwnd)) {
        throw new Exception("target window is unavailable");
      }
      RECT window, client;
      var origin = new POINT();
      var dpi = GetDpiForWindow(hwnd);
      if (dpi == 0 || !GetWindowRect(hwnd, out window) ||
          !GetClientRect(hwnd, out client) || !ClientToScreen(hwnd, ref origin)) {
        throw new Exception("could not read physical window bounds");
      }
      return new ShotBounds {
        Window = window, ClientOrigin = origin, Width = client.Right - client.Left,
        Height = client.Bottom - client.Top, Dpi = dpi
      };
    }

    public string Json() {
      return "{\"window\":" + RectJson(Window) +
        ",\"clientX\":" + ClientOrigin.X + ",\"clientY\":" + ClientOrigin.Y +
        ",\"w\":" + Width + ",\"h\":" + Height + ",\"dpi\":" + Dpi + "}";
    }
  }

  static string OpClientShot(uint pid, string path) {
    // PMv2 keeps the window and client coordinates in physical pixels even
    // when the PowerShell process itself uses a different DPI context.
    IntPtr previousDpi = SetThreadDpiAwarenessContext(new IntPtr(-4));
    if (previousDpi == IntPtr.Zero) throw new Exception("could not enter per-monitor DPI context");
    try {
      IntPtr hwnd = FindWindowByPid(pid);
      if (hwnd == IntPtr.Zero) throw new Exception("no window");
      ShotBounds before = ShotBounds.Read(hwnd, pid);
      int w = before.Window.Right - before.Window.Left;
      int h = before.Window.Bottom - before.Window.Top;
      var client = new System.Drawing.Rectangle(before.ClientOrigin.X - before.Window.Left,
        before.ClientOrigin.Y - before.Window.Top, before.Width, before.Height);
      if (w <= 0 || h <= 0 || client.Width <= 0 || client.Height <= 0 ||
          !new System.Drawing.Rectangle(0, 0, w, h).Contains(client)) {
        throw new Exception("client bounds do not fit in captured window");
      }
      using (var bitmap = PrintBitmap(hwnd, w, h))
      using (var cropped = bitmap.Clone(client, bitmap.PixelFormat)) {
        ShotBounds after = ShotBounds.Read(hwnd, pid);
        if (!before.Equals(after) || FindWindowByPid(pid) != hwnd) {
          throw new Exception("window identity, bounds, or DPI changed during capture");
        }
        cropped.Save(path, System.Drawing.Imaging.ImageFormat.Png);
        return "{\"ok\":true,\"path\":\"" + J(path) + "\",\"pid\":" + pid +
          ",\"hwnd\":\"" + hwnd.ToInt64() + "\",\"w\":" + cropped.Width + ",\"h\":" + cropped.Height +
          ",\"before\":" + before.Json() + ",\"after\":" + after.Json() + "}";
      }
    } finally { SetThreadDpiAwarenessContext(previousDpi); }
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
# Shared fail-closed helpers (#1308). This file is dot-sourced by the
# cpui-*.ps1 verify scripts, so functions defined here are available in the
# caller's scope.
#
# Invoke-IsoChecked runs one desktop op and THROWS on transport failure,
# unparseable JSON, an {"error":...} payload or ok=false — an op result can
# never be silently discarded. Ops whose result is legitimately
# data-bearing rather than pass/fail (probe/focus/ime-info/clip-get return
# found/fields instead of ok) are safe: they only carry "error" on real
# failures. Callers that must record-and-continue instead of throwing
# (cpui-isolated.ps1's Check-based flow) should parse [Iso]::RunOnDesktop
# output themselves or wrap this in try/catch.
# ---------------------------------------------------------------------------
function Invoke-IsoChecked {
  param(
    [Parameter(Mandatory=$true)][string]$DeskName,
    [Parameter(Mandatory=$true)][string]$Op,
    [string]$Arg = ""
  )
  $raw = [Iso]::RunOnDesktop($DeskName, $Op, $Arg)
  if ($null -eq $raw) { throw "Iso op '$Op' returned null" }
  $j = $null
  try { $j = $raw | ConvertFrom-Json } catch { throw "Iso op '$Op' returned unparseable JSON: $raw" }
  if ($j.PSObject.Properties.Name -contains 'error') { throw "Iso op '$Op' error: $($j.error)" }
  if ($j.PSObject.Properties.Name -contains 'ok' -and $j.ok -eq $false) { throw "Iso op '$Op' returned ok=false" }
  return $j
}

function Invoke-IsoWorker {
  param(
    [Parameter(Mandatory=$true)][string]$ScriptPath,
    [Parameter(Mandatory=$true)][string[]]$Arguments,
    [Parameter(Mandatory=$true)][string]$Profile,
    [Parameter(Mandatory=$true)][IntPtr]$Job,
    [uint32]$TimeoutMilliseconds = 15000
  )
  if ([Iso]::DeadlineFired) { throw 'The verification Job reached its deadline before worker launch.' }
  $stdout = Join-Path $Profile 'capture-worker.out'
  $stderr = Join-Path $Profile 'capture-worker.err'
  $powershell = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
  $command = [string[]](@('-NoLogo', '-NoProfile', '-NonInteractive', '-File', $ScriptPath) + $Arguments)
  $worker = [Iso]::LaunchConsoleInJob($powershell, $command, @{}, $stdout, $stderr, $Job)
  if (-not $worker -or $worker.Error) { throw "Contained capture worker launch failed: $($worker.Error)" }
  try {
    try {
      $code = [Iso]::WaitForExitCode($worker.Process, $TimeoutMilliseconds)
    } catch [TimeoutException] {
      # A blocked native call belongs to the worker. Abort the run so the
      # controller can verify that the Job, including the worker, is empty.
      [Iso]::TerminateJob($Job)
      throw
    }
    if ($code -ne 0) {
      $detail = Get-Content -LiteralPath $stderr -Raw -ErrorAction Stop
      throw "Contained capture worker exited with ${code}: $detail"
    }
    Get-Content -LiteralPath $stdout -Raw -Encoding UTF8 -ErrorAction Stop
  } finally {
    [Iso]::CloseNativeHandle($worker.Thread) | Out-Null
    [Iso]::CloseNativeHandle($worker.Process) | Out-Null
  }
}
