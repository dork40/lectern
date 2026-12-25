import os,sys
sys.path.insert(0,os.environ['REPO'])
from gi.repository import GLib
from lectern.const import DB_PATH, ensure_dirs
from lectern.db import Database
from lectern.scanner import Scanner
ensure_dirs(); db=Database(DB_PATH); db.add_folder("C:\\lib\\Audiobooks"); db.set_setting("cover_auto_fetch",False)
l=GLib.MainLoop(); s=Scanner(db); s.connect("finished",lambda *a:l.quit()); s.scan(); l.run()
for b in db.all_books()[:3]: db.save_progress(b.id,12.0)
db.set_setting("last_book",db.all_books()[0].id)
