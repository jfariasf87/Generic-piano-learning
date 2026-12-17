// Our own Bluetooth MIDI reader: built-in Windows APIs only, compiled with the csc.exe that ships with Windows.
// BleMidi            scan only (never connects)
// Add --plain to always use the plain way.
// BleMidi --connect  connect to the device named "MIDI PIANO" and print every MIDI message; keeps retrying,
//                    cycling through: pair first, faster link, plain
// BleMidi --live [minutes] [log file]   print notes live from the raw Bluetooth traffic (see HciTap.cs); needs admin rights
// BleMidi --replay file.etl             the same decoder on a recording; no admin rights needed
using System; using System.Collections.Generic; using System.Linq; using System.Threading;
using Windows.Devices.Bluetooth; using Windows.Devices.Bluetooth.Advertisement; using Windows.Devices.Bluetooth.GenericAttributeProfile;
using Windows.Devices.Enumeration; using Windows.Foundation; using Windows.Storage.Streams;
static class BleMidi {
  const string Name = "MIDI PIANO";
  static readonly Guid Service = new Guid("03b80e5a-ede8-4b33-a751-6ce34ec4c700"), Io = new Guid("7772e5db-3868-4112-a1a9-f2669d106bf3");
  static readonly DateTime T0 = DateTime.Now;
  static System.IO.StreamWriter log;
  static void Say(string s) { lock (Name) { var l = string.Format("{0,8:F3} {1}", (DateTime.Now - T0).TotalSeconds, s); Console.WriteLine(l); Console.Out.Flush(); if (log != null) { log.WriteLine(l); log.Flush(); } } }
  static volatile bool dropped;
  // Like Wait, but gives up as soon as the link drops instead of letting Windows retry for another 30 s.
  static T Try<T>(IAsyncOperation<T> op) { while (op.Status == AsyncStatus.Started) { if (dropped) { op.Cancel(); throw new Exception("link dropped before the keyboard answered"); } Thread.Sleep(5); } if (op.Status == AsyncStatus.Error) throw op.ErrorCode; return op.GetResults(); }
  static T Wait<T>(IAsyncOperation<T> op) { while (op.Status == AsyncStatus.Started) Thread.Sleep(2); if (op.Status == AsyncStatus.Error) throw op.ErrorCode; return op.GetResults(); }
  static byte[] Bytes(IBuffer b) { var r = DataReader.FromBuffer(b); var o = new byte[r.UnconsumedBufferLength]; r.ReadBytes(o); return o; }

  // BLE MIDI packet: header byte, then [timestamp byte] + MIDI bytes; running status may omit the status byte.
  static IEnumerable<byte[]> Parse(byte[] p) {
    int i = 1; byte status = 0;
    while (i < p.Length) {
      if ((p[i] & 0x80) != 0) i++;                                  // timestamp
      if (i < p.Length && (p[i] & 0x80) != 0) status = p[i++];      // new status
      if (status == 0 || status >= 0xF0) { i++; continue; }         // system messages: skip
      int n = (status & 0xF0) == 0xC0 || (status & 0xF0) == 0xD0 ? 1 : 2;
      if (i + n > p.Length) yield break;
      var m = new byte[n + 1]; m[0] = status; Array.Copy(p, i, m, 1, n); i += n; yield return m;
    }
  }

  static int Main(string[] a) {
    if (a.Contains("--selftest")) {
      var got = string.Join(" | ", Parse(new byte[] { 0x80, 0x81, 0x90, 0x3C, 0x40, 0x82, 0x3E, 0x41, 0x83, 0xC0, 0x05, 0x84, 0x80, 0x3C, 0x00 }).Select(m => BitConverter.ToString(m)));
      Console.WriteLine(got); return got == "90-3C-40 | 90-3E-41 | C0-05 | 80-3C-00" ? 0 : 1;
    }
    if (a.Length == 2 && a[0] == "--replay") return Tap(0, a[1]);
    if (a.Length > 0 && a[0] == "--live") return Live(a.Length > 1 ? double.Parse(a[1]) : 5, a.Length > 2 ? a[2] : null);
    for (int attempt = 0; ; ) {
      try { int r = Run(a.Contains("--connect"), attempt); if (!a.Contains("--connect")) return r; if (r != 2) attempt++; } catch (Exception e) { attempt++; Say("error: " + e.Message.Trim()); }
      GC.Collect(); GC.WaitForPendingFinalizers(); Thread.Sleep(3000);
    }
  }

  static int Tap(ulong addr, string file) {
    int on = 0, off = 0, other = 0, n = 0; double sum = 0, worst = 0; DateTime lost = DateTime.MinValue;
    var tap = new HciTap(addr);
    tap.Link = (up, t) => { Say(up ? "link open" + (lost > DateTime.MinValue ? ", was closed for " + (t - lost).TotalMilliseconds.ToString("F0") + " ms" : "") : "link closed"); if (!up) lost = t; };
    tap.Packet = (b, t) => {
      double ms = (DateTime.UtcNow - t).TotalMilliseconds; n++; sum += ms; worst = Math.Max(worst, ms);
      foreach (var m in Parse(b)) {
        bool press = (m[0] & 0xF0) == 0x90 && m[2] > 0, release = (m[0] & 0xF0) == 0x80 || (m[0] & 0xF0) == 0x90 && m[2] == 0;
        if (press) on++; else if (release) off++; else other++;
        Say((press ? "PRESS   " : release ? "release " : "other   ") + BitConverter.ToString(m) + (file == null ? "   " + ms.ToString("F1") + " ms after it reached the PC" : ""));
      } };
    try { tap.Run(file); } catch (Exception e) { Say("error: " + e.Message); return 1; }
    Say("presses " + on + ", releases " + off + ", other " + other + (file == null && n > 0 ? ", trace delay average " + (sum / n).ToString("F1") + " ms, worst " + worst.ToString("F1") + " ms" : ""));
    return 0;
  }

  // Keeps Windows connected (it hangs up every 30 s, see HciTap.cs) while the tap prints the notes.
  static int Live(double minutes, string logFile) {
    if (logFile != null) log = new System.IO.StreamWriter(new System.IO.FileStream(logFile, System.IO.FileMode.Create, System.IO.FileAccess.Write, System.IO.FileShare.ReadWrite));
    ulong addr = 0; var end = DateTime.Now.AddMinutes(minutes); while (addr == 0) { if (DateTime.Now > end) return 2; addr = Find(); if (addr == 0) Say("still looking for the keyboard"); }
    Console.CancelKeyPress += (s, e) => { e.Cancel = true; HciTap.StopSession(); };
    new Thread(() => { Thread.Sleep(end > DateTime.Now ? end - DateTime.Now : TimeSpan.Zero); HciTap.StopSession(); }) { IsBackground = true }.Start();
    new Thread(() => { Thread.Sleep(500); while (true) try {
      using (var dev = Wait(BluetoothLEDevice.FromBluetoothAddressAsync(addr))) using (var s = Wait(GattSession.FromDeviceIdAsync(dev.BluetoothDeviceId))) {
        s.MaintainConnection = true; while (true) Wait(dev.GetGattServicesForUuidAsync(Service, BluetoothCacheMode.Uncached)); }
      } catch (Exception e) { Say("link: " + e.Message.Trim()); Thread.Sleep(1000); } }) { IsBackground = true }.Start();
    return Tap(addr, null);
  }

  static ulong Find() {
    ulong addr = 0; var w = new BluetoothLEAdvertisementWatcher { ScanningMode = BluetoothLEScanningMode.Active };
    w.Received += (s, v) => { if (v.Advertisement.LocalName == Name && addr == 0) { addr = v.BluetoothAddress; Say("found '" + Name + "', signal " + v.RawSignalStrengthInDBm); } };
    w.Start(); for (int i = 0; i < 100 && addr == 0; i++) Thread.Sleep(100); w.Stop();
    return addr;
  }

  static int Run(bool connect, int attempt) {
    ulong addr = Find();
    if (addr == 0) { if (!connect) Say("'" + Name + "' not found"); return 2; }
    if (!connect) return 0;
    using (var dev = Wait(BluetoothLEDevice.FromBluetoothAddressAsync(addr))) return Talk(dev, attempt);
  }

  static int Talk(BluetoothLEDevice dev, int attempt) {
    dropped = false; var t = DateTime.Now; int mode = Environment.CommandLine.Contains("--plain") ? 2 : attempt % 3;
    Say("attempt " + attempt + ": " + new[] { "pair first", "faster link", "plain" }[mode]);
    dev.ConnectionStatusChanged += (d, o) => { Say("link: " + d.ConnectionStatus); if (d.ConnectionStatus == BluetoothConnectionStatus.Disconnected) dropped = true; };
    dev.ConnectionParametersChanged += (d, o) => { var c = d.GetConnectionParameters(); Say("   link interval " + c.ConnectionInterval * 1.25 + " ms, latency " + c.ConnectionLatency + ", timeout " + c.LinkTimeout * 10 + " ms"); };
    var session = Wait(GattSession.FromDeviceIdAsync(dev.BluetoothDeviceId));
    Say("   packet size at start " + session.MaxPduSize); session.MaxPduSizeChanged += (x, o) => Say(x.MaxPduSize > 23 ? "   handshake answered: packet size now " + x.MaxPduSize : "   packet size reset");
    var keep = mode == 1 ? dev.RequestPreferredConnectionParameters(BluetoothLEPreferredConnectionParameters.ThroughputOptimized) : null;
    if (keep != null) Say("   faster link requested: " + keep.Status);
    if (mode == 0) {
      var cp = dev.DeviceInformation.Pairing; Say("   can pair " + cp.CanPair + ", already paired " + cp.IsPaired);
      cp.Custom.PairingRequested += (x, o) => { Say("   pairing kind " + o.PairingKind); o.Accept(); };
      var pr = Wait(cp.Custom.PairAsync(DevicePairingKinds.ConfirmOnly, DevicePairingProtectionLevel.None)); Say("   pairing result: " + pr.Status);
    }
    var all = Try(dev.GetGattServicesForUuidAsync(Service, BluetoothCacheMode.Uncached)); Say("services: " + all.Status + " (" + all.Services.Count + ") after " + (DateTime.Now - t).TotalSeconds.ToString("F1") + " s");
    GattCharacteristic io = null;
    foreach (var s in all.Services) { Say("service " + s.Uuid); var cs = Wait(s.GetCharacteristicsAsync(BluetoothCacheMode.Uncached)); if (cs.Status != GattCommunicationStatus.Success) { Say("   " + cs.Status); continue; }
      foreach (var c in cs.Characteristics) { Say("   " + c.Uuid + " " + c.CharacteristicProperties); if (c.Uuid == Io) io = c; } }
    if (io == null) { Say("no MIDI characteristic"); return 4; }
    io.ValueChanged += (c, v) => { var b = Bytes(v.CharacteristicValue); Say(string.Join(" | ", Parse(b).Select(m => BitConverter.ToString(m))) + "   raw " + BitConverter.ToString(b)); };
    Wait(io.ReadValueAsync(BluetoothCacheMode.Uncached));           // the spec asks clients to read once after connecting
    Say("subscribe: " + Wait(io.WriteClientCharacteristicConfigurationDescriptorAsync(GattClientCharacteristicConfigurationDescriptorValue.Notify)) + " - play some keys");
    while (!dropped) Thread.Sleep(200); GC.KeepAlive(keep);
    return 0;
  }
}
