"""Native power/lock UI against QMP-only disposable installed disk."""
import re, time

ROWS={'Sleep':5,'Restart':6,'Shutdown':7,'Lock':9,'Logout':10}
HEIGHTS=[23,9,23,23,9,23,23,23,9,23,23]

def controller(qmp,read,wait,dims):
    def click(x,y):
        qmp('input-send-event',{'events':[
            {'type':'abs','data':{'axis':'x','value':round(x*32767/(dims[0]-1))}},
            {'type':'abs','data':{'axis':'y','value':round(y*32767/(dims[1]-1))}}]})
        time.sleep(.2)
        for down in (True,False):
            qmp('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]});time.sleep(.2)
    def action(name):
        trace=read();offset=len(trace)
        x,y=map(int,re.findall(r'desktop system menu anchor (\d+),(\d+)',trace)[-1]);click(x,y)
        wait(lambda t:'desktop system menu open=true' in t[offset:],'Native system menu',35)
        # Same measured menu-row model used by the nested native acceptance.
        click(x+24,42+sum(HEIGHTS[:ROWS[name]]));return offset
    def lock():
        mark=action('Lock')
        wait(lambda t:'session secure frame screen=Locked' in t[mark:] and 'ui=1 clients=0' in t[mark:],'Native opaque lock',45)
        points=re.findall(r'session primary button center=(-?\d+),(-?\d+)',read()[mark:]);assert points
        click(*map(int,points[-1]))
        wait(lambda t:'session screen Locked->Desktop' in t[mark:],'Passwordless account unlock',45)
    def power(name,confirm=True):
        mark=action(name)
        wait(lambda t:f'session dialog open action={name}' in t[mark:] and 'session power modal frame' in t[mark:],'Native confirmation',45)
        which='Confirm' if confirm else 'Cancel'
        p=re.findall(rf'session dialog button {which} center=(-?\d+),(-?\d+)',read()[mark:]);assert p
        click(*map(int,p[-1]))
        if not confirm:
            wait(lambda t:f'session dialog cancel action={name}' in t[mark:],'Cancelled native power',45)
            assert 'native power dispatch' not in read()[mark:]
        return mark
    return lock,power
