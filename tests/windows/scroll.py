
import os,sys,time
sys.path.insert(0,os.environ['REPO'])
from lectern.app import Application
from gi.repository import GLib
app=Application()
def go():
    n=0
    bs=app.db.all_books()
    if len(sys.argv)>1:
        app.db.save_progress(bs[0].id,20.0); app.db.save_progress(bs[1].id,20.0); app.quit(); return False
    w=app.window; f=w.get_focus(); c=[]
    while f and len(c)<6: c.append(type(f).__name__); f=f.get_parent()
    a=w.library.scroller.get_vadjustment()
    print("SCROLL",a.get_value(),a.get_upper(),a.get_page_size(),"active",w.is_active(),'>'.join(c),flush=True); app.quit(); return False
GLib.timeout_add(9000,go)
last=[None]
def watch():
    w=app.window
    if w:
        f=w.get_focus(); c=[]
        while f and len(c)<3: c.append(type(f).__name__); f=f.get_parent()
        v=(w.library.scroller.get_vadjustment().get_value(),w.library.scroller.get_vadjustment().get_upper(),w.is_active(),'>'.join(c),w.library.stack.get_visible_child_name())
        if v!=last[0]: last[0]=v; print("SCROLL..",round(time.time()%100,2),v,flush=True)
    return True
GLib.timeout_add(20,watch)
app.run([])
