// Reads the keyboard's notes from Windows' own Bluetooth trace (provider BTHPORT, event 402 = raw radio packets).
// Why: this keyboard never answers a read of item 9 (preferred connection timing, 0x2A04). Windows sends that read on
// every connection and waits 30 s, so its normal MIDI setup never finishes. The notes arrive anyway; this picks them up.
// Only packets on the keyboard's own connection are decoded; other Bluetooth devices are ignored. Live use needs admin rights.
using System; using System.Runtime.InteropServices;
sealed class HciTap {
  const string Session = "LexkeysBluetooth"; const int PropsSize = 120, LogfileSize = 448;
  static Guid Provider = new Guid("8A1F9517-3A8C-4A9E-A018-4F17A200F277");
  [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate void RecordCallback(IntPtr record);
  [DllImport("advapi32", CharSet = CharSet.Unicode)] static extern int StartTraceW(out ulong h, string name, IntPtr props);
  [DllImport("advapi32", CharSet = CharSet.Unicode)] static extern int ControlTraceW(ulong h, string name, IntPtr props, uint code);
  [DllImport("advapi32")] static extern int EnableTraceEx2(ulong h, ref Guid provider, uint code, byte level, ulong any, ulong all, uint timeout, IntPtr p);
  [DllImport("advapi32", SetLastError = true)] static extern ulong OpenTraceW(IntPtr logfile);
  [DllImport("advapi32")] static extern int ProcessTrace(ulong[] h, uint n, IntPtr start, IntPtr end);
  [DllImport("advapi32")] static extern int CloseTrace(ulong h);

  public Action<byte[], DateTime> Packet;      // one Bluetooth MIDI packet, and when Windows received it
  public Action<bool, DateTime> Link;          // connected / disconnected
  readonly ulong address; int link = -1; readonly RecordCallback cb; ulong trace;
  public HciTap(ulong address) { this.address = address; cb = OnRecord; }   // address 0: the first connection seen

  static IntPtr Props() {
    var p = Marshal.AllocHGlobal(PropsSize + 1024); for (int i = 0; i < PropsSize + 1024; i += 4) Marshal.WriteInt32(p, i, 0);
    Marshal.WriteInt32(p, 0, PropsSize + 1024); Marshal.WriteInt32(p, 40, 1); Marshal.WriteInt32(p, 44, 0x20000);
    Marshal.WriteInt32(p, 48, 4); Marshal.WriteInt32(p, 52, 16); Marshal.WriteInt32(p, 56, 64);   // small buffers: less waiting
    Marshal.WriteInt32(p, 64, 0x100 | 0x10); Marshal.WriteInt32(p, 68, 1);                         // real time, flush every 1 ms
    Marshal.WriteInt32(p, 116, PropsSize); return p;
  }
  public static void StopSession() { var p = Props(); ControlTraceW(0, Session, p, 1); Marshal.FreeHGlobal(p); }

  // file == null: live. Blocks until the file ends or the session is stopped.
  public void Run(string file) {
    if (file == null) {
      StopSession(); ulong h; var p = Props(); int e = StartTraceW(out h, Session, p); Marshal.FreeHGlobal(p);
      if (e != 0) throw new Exception(e == 5 ? "needs admin rights" : "could not start the recorder, code " + e);
      e = EnableTraceEx2(h, ref Provider, 1, 5, ulong.MaxValue, 0, 0, IntPtr.Zero);
      if (e != 0) { StopSession(); throw new Exception("could not listen to Bluetooth, code " + e); }
    }
    var l = Marshal.AllocHGlobal(LogfileSize); for (int i = 0; i < LogfileSize; i += 4) Marshal.WriteInt32(l, i, 0);
    Marshal.WriteIntPtr(l, file != null ? 0 : 8, Marshal.StringToHGlobalUni(file ?? Session));
    Marshal.WriteInt32(l, 28, 0x10000000 | (file == null ? 0x100 : 0));
    Marshal.WriteIntPtr(l, 424, Marshal.GetFunctionPointerForDelegate(cb));
    trace = OpenTraceW(l); if (trace == ulong.MaxValue) throw new Exception("could not open the trace, code " + Marshal.GetLastWin32Error());
    int r = ProcessTrace(new[] { trace }, 1, IntPtr.Zero, IntPtr.Zero); CloseTrace(trace); GC.KeepAlive(cb);
    if (r != 0) throw new Exception("reading the trace failed, code " + r);
  }

  void OnRecord(IntPtr r) {
    if (Marshal.ReadInt16(r, 40) != 402) return;
    int n = (ushort)Marshal.ReadInt16(r, 86); var u = Marshal.ReadIntPtr(r, 96); if (n < 8) return;
    var d = new byte[n]; Marshal.Copy(u, d, 0, n);
    int len = Math.Min(BitConverter.ToInt32(d, 4), n - 8); if (len <= 0) return;
    var b = new byte[len]; Array.Copy(d, 8, b, 0, len);
    var when = DateTime.FromFileTimeUtc(Marshal.ReadInt64(r, 16));
    if (d[3] == 2) OnEvent(b, when); else if (d[3] == 3) OnData(b, when);     // 2 = radio event, 3 = data from a device
  }

  void OnEvent(byte[] b, DateTime when) {
    if (b[0] == 0x3E && b.Length >= 13 && (b[2] == 0x01 || b[2] == 0x0A || b[2] == 0x29) && b[3] == 0) {
      ulong a = 0; for (int i = 5; i >= 0; i--) a = a << 8 | b[8 + i];
      if (address != 0 ? a != address : link >= 0) return;
      link = (b[4] | b[5] << 8) & 0xFFF; if (Link != null) Link(true, when);
    } else if (b[0] == 0x05 && b.Length >= 6 && link >= 0 && ((b[3] | b[4] << 8) & 0xFFF) == link) { link = -1; if (Link != null) Link(false, when); }
  }

  void OnData(byte[] b, DateTime when) {
    if (b.Length < 12 || link < 0) return; int h = b[0] | b[1] << 8;
    if ((h & 0xFFF) != link || (h >> 12 & 3) == 1) return;                    // other device, or a continuation piece
    int len = b[4] | b[5] << 8, cid = b[6] | b[7] << 8; if (cid != 4 || b[8] != 0x1B || len < 5 || 8 + len > b.Length) return;
    if ((b[11] & 0x80) == 0) return;                                          // Bluetooth MIDI packets start with the top bit set
    var m = new byte[len - 3]; Array.Copy(b, 11, m, 0, m.Length); if (Packet != null) Packet(m, when);
  }
}
