"""Tito, hand-plotted on the Sport Lite grid. Both faces share the same markings."""
from PIL import Image

FUR = {
    'g': (105, 90, 83), 's': (64, 56, 57), 'w': (211, 191, 164),
    'k': (0, 0, 0), 'p': (165, 98, 98), 'b': (23, 96, 222),
    'c': (65, 191, 255), 'i': (245, 249, 255), 'r': (255, 114, 97),
}
HEAD = [
    '  gg         gg  ',
    '  ggg       ggg  ',
    '  gpgg   b ggpg  ',
    '  gppgggbcggppg  ',
    '  gggggbcbggggg  ',
    '  sgggbbggggggs  ',
]
SLEEP = [
    ' sgggggggggggggs ',
    ' swwgggggggggwws ',
    'sswwkgggwgggkwwss',
    ' swwwkkwwwkkwwws ',
    '  swwwwkkkwwwws  ',
    '   swwwwkwwwws   ',
    '    sswwwwwss    ',
    '      sssss      ',
]
STARTLED = [
    ' sggwwgggggwwggs ',
    ' sggiiigggiiiggs ',
    'sswwikcgwgckiwwss',
    ' swwwccwwwccwwws ',
    '  swwwwkkkwwwws  ',
    '   swwwwwwwwws   ',
    '    swwkkkwws    ',
    '     swwrwws     ',
    '       sss       ',
]


def face(awake):
    panel = Image.new('RGB', (32,16))
    for y,row in enumerate(HEAD + (STARTLED if awake else SLEEP)):
        assert len(row) == 17, row
        for x,key in enumerate(row):
            if key in FUR:
                rgb = FUR[key]
                if not awake:
                    rgb = tuple(round(v*.66) for v in rgb)
                panel.putpixel((x+(4 if awake else 7),y+1),rgb)
    return panel


def idle():
    return face(False)


def startled():
    panel = face(True)
    for x,y,shape,color in [
        (22,3,('11110','00001','00001','00110','00100','00000','00100'),(255,184,40)),
        (29,2,('11','11','11','11','11','00','11','11'),(255,59,37)),
        (0,2,('001','101','010','000','110'),(255,117,55)),
    ]:
        for j,row in enumerate(shape):
            for i,bit in enumerate(row):
                if bit == '1':
                    panel.putpixel((x+i,y+j), color)
    return panel
