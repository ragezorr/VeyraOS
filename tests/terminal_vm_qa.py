"""Keyboard/mouse QA for real terminal in an owned QEMU Veyra desktop.
No host command execution: QMP keys are delivered only to the guest.
"""
import re
import time

def terminal_qa(qmp, read, wait, capture, out, dims):
    # Use current status-bar geometry, not hardcoded screenshot coordinates.
    text=read()
    x,y=map(int,re.findall(r"desktop spotlight anchor (\d+),(\d+)",text)[-1])
    offset=len(text)
    def key(k):
        qmp("send-key",{"keys":[{"type":"qcode","data":k}],"hold-time":100})
        time.sleep(.30)
    def type_text(value):
        for char in value:
            key({" ":"spc","-":"minus",";":"semicolon"}.get(char,char))
    qmp("input-send-event",{"events":[
        {"type":"abs","data":{"axis":"x","value":round(x*32767/(dims[0]-1))}},
        {"type":"abs","data":{"axis":"y","value":round(y*32767/(dims[1]-1))}}]})
    time.sleep(1)
    for down in [True,False]:
        qmp("input-send-event",{"events":[{"type":"btn","data":{"button":"left","down":down}}]})
        time.sleep(.20)
    wait(lambda t:"desktop spotlight menu open=true" in t[offset:],"Terminal Spotlight",60)
    type_text("terminal")
    wait(lambda t:"desktop spotlight preview query_chars=8" in t[offset:] and
          re.search(r"spotlight results .*apps=1.*total=1",t[offset:]),"Unique packaged Terminal result",90)
    time.sleep(2); key("ret")
    wait(lambda t:"dock external mapped id=foot" in t[offset:] and
          "dock external slot id=foot" in t[offset:],"Real terminal mapped and Dock slot",90)
    time.sleep(2)
    capture("03-terminal")
    before=(out/"03-terminal.ppm").read_bytes()
    type_text("id")
    key("ret")
    time.sleep(3)
    type_text("echo veyra-terminal-ok")
    key("ret")
    time.sleep(3)
    capture("04-terminal-command")
    assert (out/"04-terminal-command.ppm").read_bytes()!=before
    mark=len(read())
    type_text("exit")
    key("ret")
    wait(lambda t:"dock external unmapped id=foot" in t[mark:] or
          "client surface unmapped" in t[mark:],"Real shell exit closed terminal",90)
    return {"spotlight":True,"dock_mapped":True,"shell_exit_unmapped":True,
            "commands_typed":["id","echo veyra-terminal-ok","exit"],"physical_disks":False}
