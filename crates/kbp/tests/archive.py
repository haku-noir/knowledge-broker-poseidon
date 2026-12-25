"""tests/archive.rs が呼ぶ。使い方: archive.py <archive/ のフォルダ> broken <作る先> / relist <写しのフォルダ>...

broken は、make_sample.py の壊し方の一つずつで、壊れた見本を作る。damaged は一覧がそのままのもの、remade は
一覧も作り直したもの。relist は、写しのフォルダの一覧を作り直す。"""
import os
import sys

sys.path.insert(0, sys.argv[1])
sys.dont_write_bytecode = True
from make_sample import BROKEN, build, relist  # noqa: E402

if sys.argv[2] == "broken":
    for at, (_, act) in enumerate(BROKEN):
        for kind in ("damaged", "remade"):
            folder = os.path.join(sys.argv[3], "%s-%d" % (kind, at))
            build(folder)
            act(folder)
            if kind == "remade":
                relist(folder)
    sys.stdout.write(str(len(BROKEN)))
else:
    for folder in sys.argv[3:]:
        relist(folder)
