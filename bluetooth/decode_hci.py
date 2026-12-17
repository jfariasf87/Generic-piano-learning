"""Decodes 'time type hex' lines exported from the Windows Bluetooth trace (BTHPORT event 402) into readable steps."""
import struct, sys
ATT = {1:'Error',2:'MTU request',3:'MTU response',4:'Find info req',5:'Find info rsp',6:'Find by type value req',7:'Find by type value rsp',8:'Read by type req',9:'Read by type rsp',0xA:'Read req',0xB:'Read rsp',0x10:'Read by group type req',0x11:'Read by group type rsp',0x12:'Write req',0x13:'Write rsp',0x1B:'Notification',0x1D:'Indication',0x1E:'Confirm',0x52:'Write cmd'}
SMP = {1:'Pairing request',2:'Pairing response',5:'Pairing failed',0xB:'Security request'}
L2 = {1:'Command reject',0x12:'Connection parameter update request',0x13:'Connection parameter update response',0x14:'LE credit connection req',0x17:'Enhanced credit req'}
LE = {1:'connection complete',2:'advertising',3:'connection update complete',4:'remote features',6:'remote parameter request',7:'data length change',0xA:'enhanced connection complete',0xC:'phy update complete',0xD:'extended advertising'}
CMD = {0x0406:'disconnect',0x041D:'read remote version',0x200D:'create connection',0x2013:'connection update',0x2016:'read remote features',0x2020:'accept parameter request',0x2022:'set data length',0x2032:'set phy',0x2043:'extended create connection',0x2019:'start encryption'}
EVT = {5:'DISCONNECTED',8:'encryption change',0xC:'remote version',0xE:'command complete',0xF:'command status',0x13:'packets completed'}
def l2cap(cid, p):
    if cid == 4 and p:
        n = ATT.get(p[0], hex(p[0])); b = p[1:]
        if p[0] == 1 and len(b) >= 4: return f"ATT Error for {ATT.get(b[0],hex(b[0]))} handle {struct.unpack_from('<H',b,1)[0]:#06x} code {b[3]:#04x}"
        if p[0] in (2,3): return f"ATT {n} {struct.unpack_from('<H',b)[0]}"
        if p[0] in (6,8,0x10) and len(b) >= 6:
            s, e, u = struct.unpack_from('<HHH', b); return f"ATT {n} {s:#06x}-{e:#06x} type {u:#06x}" + (f" value {b[6:].hex()}" if b[6:] else '')
        return f"ATT {n} {b.hex()}"
    if cid == 6 and p: return f"PAIRING {SMP.get(p[0],hex(p[0]))} {p[1:].hex()}"
    if cid == 5 and p:
        extra = ' min/max/lat/timeout ' + str(struct.unpack_from('<HHHH', p, 4)) if p[0] == 0x12 and len(p) >= 12 else ' ' + p[4:].hex()
        return f"SIGNAL {L2.get(p[0],hex(p[0]))}{extra}"
    return f"channel {cid:#x} {p.hex()}"
for line in open(sys.argv[1]):
    t, k, *h = line.split()
    d = bytes.fromhex(h[0]) if h else b''
    k = int(k); who = {1:'PC cmd',2:'event '}.get(k, f'type{k} ')
    if k == 1:
        op = struct.unpack_from('<H', d)[0]
        if op in (0x2042,0x2041,0x2037,0x2036,0x2039): continue
        txt = f"{CMD.get(op, hex(op))} {d[3:].hex()}"
    elif k == 2:
        c = d[0]
        if c == 0x3E:
            if d[2] in (2,0xD): continue
            txt = f"LE {LE.get(d[2],hex(d[2]))} {d[3:].hex()}"
        elif c == 0xE: txt = f"command complete {CMD.get(struct.unpack_from('<H',d,3)[0],hex(struct.unpack_from('<H',d,3)[0]))} status {d[5:].hex()[:8]}"
        elif c == 0xF: txt = f"command status {CMD.get(struct.unpack_from('<H',d,4)[0],hex(struct.unpack_from('<H',d,4)[0]))} status {d[2]}"
        else: txt = f"{EVT.get(c,hex(c))} {d[2:].hex()}"
    else:
        hd, n = struct.unpack_from('<HH', d); pb = hd >> 12 & 3
        if pb == 1: txt = f"h{hd&0xFFF:#x} (continued) {d[4:].hex()}"
        elif len(d) >= 8: ln, cid = struct.unpack_from('<HH', d, 4); txt = f"h{hd&0xFFF:#x} pb{pb} {l2cap(cid, d[8:8+ln])}"
        else: txt = d.hex()
    print(t[:12], who, txt)
