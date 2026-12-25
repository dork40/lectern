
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
GLib.timeout_add(14000,go)
last=[None]
def watch():
    w=app.window
    if w:
        f=w.get_focus(); c=[]
        while f and len(c)<3: c.append(type(f).__name__); f=f.get_parent()
        v=(w.library.scroller.get_vadjustment().get_value(),w.library.scroller.get_vadjustment().get_upper(),w.is_active(),'>'.join(c),w.library.stack.get_visible_child_name())
        if v!=last[0]: last[0]=v; print('SCROLL..',round(time.time()%100,2),v,(w.get_width(),w.get_height()),flush=True)
    return True
GLib.timeout_add(20,watch)

import ctypes
from ctypes import wintypes as wt
u=ctypes.WinDLL("user32")
from lectern.win import shell
H=[None]
def hwnd():
    if H[0]: return H[0]
    found=[]
    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def each(h,_):
        t=ctypes.create_unicode_buffer(64); u.GetWindowTextW(wt.HWND(h),t,64)
        if t.value=="Lectern" and u.IsWindowVisible(wt.HWND(h)): found.append(h)
        return True
    u.EnumThreadWindows(ctypes.windll.kernel32.GetCurrentThreadId(),each,0); H[0]=found[0]; print("SCROLL hwnd",len(found)); return found[0]
def size(m):
    r=wt.RECT(); u.GetClientRect(wt.HWND(hwnd()),ctypes.byref(r)); w=app.window
    print("SCROLL size",m,(r.right,r.bottom),"zoomed",bool(u.IsZoomed(wt.HWND(hwnd()))),"gtk",w.is_maximized(),(w.get_width(),w.get_height()),flush=True); return False
def fg():
    p=wt.POINT(0,0); u.ClientToScreen(wt.HWND(hwnd()),ctypes.byref(p)); u.SetCursorPos(p.x+575,p.y+540); u.SetForegroundWindow(wt.HWND(hwnd())); size("start"); return False
def at(ms,f): GLib.timeout_add(ms,lambda:(f(),False)[1])
at(3000,fg)
at(6000,app.window and None or (lambda: app.window.open_now_playing()))
at(7000,lambda:u.PostMessageW(wt.HWND(hwnd()),0x112,0xF030,0))
at(8500,lambda:size("maximised"))
def speed():
    from lectern.ui.widgets import SpeedButton
    def find(w):
        if isinstance(w,SpeedButton): return w
        c=w.get_first_child()
        while c:
            r=find(c)
            if r: return r
            c=c.get_next_sibling()
    find(app.window.now_playing).popup()
at(9000,speed); at(10000,lambda:size("menu open"))
at(10500,lambda:u.PostMessageW(wt.HWND(hwnd()),0x112,0xF120,0)); at(12000,lambda:size("restored"))
at(12500,app.window and None or (lambda: app.window.close_now_playing()))
app.run([])
