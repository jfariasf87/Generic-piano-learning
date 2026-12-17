package local.lexkeys;

import android.Manifest;
import android.app.Activity;
import android.bluetooth.*;
import android.bluetooth.le.*;
import android.content.*;
import android.content.pm.PackageManager;
import android.os.*;
import android.util.Log;
import android.view.Gravity;
import android.widget.*;
import java.util.*;

/** Finds the keyboard over Bluetooth, tries several ways of talking to it, and shows every step and note. */
@SuppressWarnings({"deprecation", "MissingPermission"})
public class Main extends Activity {
    static final UUID SERVICE = UUID.fromString("03b80e5a-ede8-4b33-a751-6ce34ec4c700");
    static final UUID IO = UUID.fromString("7772e5db-3868-4112-a1a9-f2669d106bf3");
    static final UUID CCCD = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb");
    static final String[] WAYS = {"plain, no handshake", "wait 2 s first", "fast link", "handshake first", "pair first"};
    static final int STEP_MS = 12000;

    final Handler ui = new Handler(Looper.getMainLooper());
    final long t0 = SystemClock.elapsedRealtime();
    TextView log;
    ScrollView scroll;
    Button go;
    BluetoothAdapter adapter;
    BluetoothDevice device;
    BluetoothGatt gatt;
    int way = 0, notes = 0;
    boolean running, live;

    @Override protected void onCreate(Bundle b) {
        super.onCreate(b);
        LinearLayout v = new LinearLayout(this);
        v.setOrientation(LinearLayout.VERTICAL);
        int d = (int) (12 * getResources().getDisplayMetrics().density);
        v.setPadding(d, 3 * d, d, d);
        go = new Button(this);
        go.setText("Connect to keyboard");
        go.setOnClickListener(x -> { if (running) stop("stopped"); else start(); });
        log = new TextView(this);
        log.setTextIsSelectable(true);
        scroll = new ScrollView(this);
        scroll.addView(log);
        v.addView(go, new LinearLayout.LayoutParams(-1, -2));
        v.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));
        setContentView(v);
        BluetoothManager m = (BluetoothManager) getSystemService(BLUETOOTH_SERVICE);
        adapter = m == null ? null : m.getAdapter();
        registerReceiver(bond, new IntentFilter(BluetoothDevice.ACTION_BOND_STATE_CHANGED));
        say("Android " + Build.VERSION.RELEASE + ", " + Build.MODEL);
    }

    @Override protected void onDestroy() { stop("closed"); unregisterReceiver(bond); super.onDestroy(); }

    void say(String s) {
        String line = String.format(Locale.US, "%7.2f  %s", (SystemClock.elapsedRealtime() - t0) / 1000.0, s);
        Log.i("lexkeys", line);
        ui.post(() -> { log.append(line + "\n"); scroll.post(() -> scroll.fullScroll(ScrollView.FOCUS_DOWN)); });
    }

    void start() {
        String[] need = Build.VERSION.SDK_INT >= 31
            ? new String[]{Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT}
            : new String[]{Manifest.permission.ACCESS_FINE_LOCATION};
        for (String p : need) if (checkSelfPermission(p) != PackageManager.PERMISSION_GRANTED) { requestPermissions(need, 1); return; }
        if (adapter == null || !adapter.isEnabled()) { say("Turn on Bluetooth first"); return; }
        running = true; way = 0;
        go.setText("Stop");
        scan();
    }

    @Override public void onRequestPermissionsResult(int c, String[] p, int[] r) {
        for (int x : r) if (x != PackageManager.PERMISSION_GRANTED) { say("Permission needed to use Bluetooth"); return; }
        if (r.length > 0) start();
    }

    void stop(String why) {
        running = live = false;
        ui.removeCallbacksAndMessages(null);
        if (adapter != null && adapter.isEnabled() && device == null && adapter.getBluetoothLeScanner() != null)
            try { adapter.getBluetoothLeScanner().stopScan(found); } catch (SecurityException ignored) { }
        close();
        go.setText("Connect to keyboard");
        say(why);
    }

    void close() { if (gatt != null) { gatt.disconnect(); gatt.close(); gatt = null; } }

    void scan() {
        if (!running) return;
        device = null;
        say("looking for the keyboard...");
        adapter.getBluetoothLeScanner().startScan(null, new ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build(), found);
    }

    final ScanCallback found = new ScanCallback() {
        @Override public void onScanResult(int t, ScanResult r) {
            ScanRecord rec = r.getScanRecord();
            if (!running || device != null || rec == null || rec.getServiceUuids() == null || !rec.getServiceUuids().contains(new ParcelUuid(SERVICE))) return;
            device = r.getDevice();
            adapter.getBluetoothLeScanner().stopScan(this);
            say("found '" + rec.getDeviceName() + "', signal " + r.getRssi());
            ui.postDelayed(Main.this::connect, 300);
        }
        @Override public void onScanFailed(int e) { say("scan failed, code " + e); }
    };

    void connect() {
        if (!running) return;
        say("--- try " + (way + 1) + " of " + WAYS.length + ": " + WAYS[way]);
        gatt = device.connectGatt(this, false, cb, BluetoothDevice.TRANSPORT_LE);
        arm("connecting");
    }

    /** Moves on to the next way if the keyboard does not answer in time. */
    void arm(String step) {
        ui.removeCallbacks(timeout);
        waiting = step;
        ui.postDelayed(timeout, STEP_MS);
    }
    String waiting = "";
    final Runnable timeout = () -> fail("no answer while " + waiting);

    void fail(String why) {
        if (!running) return;
        live = false;
        ui.removeCallbacks(timeout);
        say(why);
        close();
        if (++way >= WAYS.length) { stop("None of the " + WAYS.length + " ways worked"); return; }
        ui.postDelayed(this::scan, 2500);
    }

    void discover() { if (gatt == null) return; say("asking for its services"); arm("listing services"); gatt.discoverServices(); }

    final BroadcastReceiver bond = new BroadcastReceiver() {
        @Override public void onReceive(Context c, Intent i) {
            int s = i.getIntExtra(BluetoothDevice.EXTRA_BOND_STATE, 0);
            say("pairing: " + (s == BluetoothDevice.BOND_BONDED ? "paired" : s == BluetoothDevice.BOND_BONDING ? "in progress" : "not paired"));
            if (running && way == 4 && s != BluetoothDevice.BOND_BONDING) discover();
        }
    };

    final BluetoothGattCallback cb = new BluetoothGattCallback() {
        @Override public void onConnectionStateChange(BluetoothGatt g, int status, int state) {
            ui.post(() -> {
                if (g != gatt) return;
                if (state != BluetoothProfile.STATE_CONNECTED) { fail("link closed, code " + status); return; }
                say("link open");
                arm("preparing");
                if (way == 0) discover();
                else if (way == 1) ui.postDelayed(Main.this::discover, 2000);
                else if (way == 2) { g.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH); ui.postDelayed(Main.this::discover, 600); }
                else if (way == 3) g.requestMtu(185);
                else if (!device.createBond()) discover();
            });
        }
        @Override public void onMtuChanged(BluetoothGatt g, int mtu, int status) {
            ui.post(() -> { if (g != gatt) return; say("handshake answered, size " + mtu + ", code " + status); if (way == 3 && !live) discover(); });
        }
        @Override public void onServicesDiscovered(BluetoothGatt g, int status) {
            ui.post(() -> {
                if (g != gatt) return;
                say("services answered, code " + status);
                BluetoothGattCharacteristic io = null;
                for (BluetoothGattService s : g.getServices()) {
                    say("  service " + s.getUuid());
                    for (BluetoothGattCharacteristic c : s.getCharacteristics()) { say("    " + c.getUuid() + " properties " + c.getProperties()); if (c.getUuid().equals(IO)) io = c; }
                }
                if (io == null) { fail("no MIDI channel offered"); return; }
                arm("turning on notes");
                g.setCharacteristicNotification(io, true);
                BluetoothGattDescriptor d = io.getDescriptor(CCCD);
                if (d == null) { fail("no notification switch"); return; }
                d.setValue(BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE);
                g.writeDescriptor(d);
            });
        }
        @Override public void onDescriptorWrite(BluetoothGatt g, BluetoothGattDescriptor d, int status) {
            ui.post(() -> {
                if (g != gatt) return;
                if (status != 0) { fail("could not turn on notes, code " + status); return; }
                ui.removeCallbacks(timeout);
                live = true;
                say("CONNECTED with '" + WAYS[way] + "'. Play some keys!");
                g.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH);
            });
        }
        @Override public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c) {
            for (byte[] m : BleMidi.parse(c.getValue())) say(BleMidi.describe(m));
        }
    };
}
