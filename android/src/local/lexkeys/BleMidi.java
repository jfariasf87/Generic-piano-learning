package local.lexkeys;

import java.util.ArrayList;
import java.util.List;

/** Splits a Bluetooth MIDI packet into MIDI messages. No Android code, so it can be tested on a PC. */
final class BleMidi {
    static List<byte[]> parse(byte[] p) {
        List<byte[]> out = new ArrayList<>();
        int i = 1, status = 0; // byte 0 is the packet header
        while (i < p.length) {
            if ((p[i] & 0x80) != 0) i++; // timestamp
            if (i < p.length && (p[i] & 0x80) != 0) status = p[i++] & 0xFF; // otherwise: running status
            if (status < 0x80 || status >= 0xF0) { i++; continue; }
            int n = (status & 0xF0) == 0xC0 || (status & 0xF0) == 0xD0 ? 1 : 2;
            if (i + n > p.length) break;
            byte[] m = new byte[n + 1];
            m[0] = (byte) status;
            System.arraycopy(p, i, m, 1, n);
            i += n;
            out.add(m);
        }
        return out;
    }

    static String describe(byte[] m) {
        String[] names = {"C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"};
        int s = m[0] & 0xF0, a = m[1], b = m.length > 2 ? m[2] : 0;
        String note = names[a % 12] + (a / 12 - 1);
        if (s == 0x90 && b > 0) return "PRESS " + note + " strength " + b;
        if (s == 0x80 || s == 0x90) return "release " + note;
        if (s == 0xC0) return "instrument " + a;
        if (s == 0xB0) return "control " + a + " = " + b;
        return "message " + Integer.toHexString(m[0] & 0xFF) + " " + a + " " + b;
    }

    public static void main(String[] x) {
        StringBuilder sb = new StringBuilder();
        for (byte[] m : parse(new byte[]{(byte) 0x80, (byte) 0x81, (byte) 0x90, 0x3C, 0x40, (byte) 0x82, 0x3E, 0x41, (byte) 0x83, (byte) 0xC0, 5, (byte) 0x84, (byte) 0x80, 0x3C, 0}))
            sb.append(describe(m)).append("; ");
        String want = "PRESS C4 strength 64; PRESS D4 strength 65; instrument 5; release C4; ";
        System.out.println(sb);
        if (!sb.toString().equals(want)) System.exit(1);
    }
}
