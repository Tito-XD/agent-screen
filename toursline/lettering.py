"""Native 3×5 lettering for the right-hand 19 columns of the 32×16 display."""
from functools import lru_cache

# Each digit is one row of three pixels, most significant bit first.
# Square corners fill the cell. C keeps its aperture, D keeps two cut
# corners and R has a notch at the waist to distinguish it from A.
ROWS = {
    'A':'75755','B':'65656','C':'74447','D':'65556','E':'74747','F':'74744',
    'G':'74557','H':'55755','I':'72227','J':'71157','K':'55655','L':'44447',
    'M':'57555','N':'65555','O':'75557','P':'75744','Q':'75573','R':'75655',
    'S':'74717','T':'72222','U':'55557','V':'55552','W':'55575','X':'55255',
    'Y':'55222','Z':'71247','?':'71202',
}
# The terminal BMP cannot move. Use distinct compact labels for long names.
COMPACT = {
    'claude':'CLAUD','gemini':'GEM','cursor':'CURSR','opencode':'OCODE',
    'copilot':'COPIL','windsurf':'WIND','codebuddy':'CBUD','antigravity':'AGY',
    'auggie':'AUG','hermes':'HERM','openclaw':'CLAW','workbuddy':'WBUD',
    'nowledge':'NMEM',
}
STATUS = {
    'working':('RUN',(56,211,144)), 'approval':('OK?',(255,172,44)),
    'question':('ASK',(75,193,254)), 'waiting':('WAIT',(255,191,61)),
    'error':('ERR',(255,77,73)), 'done':('DONE',(56,211,144)),
}
WIDTH = 19

GLYPH_WIDTH = 3
PITCH = GLYPH_WIDTH + 1


@lru_cache(maxsize=96)
def lettering(word):
    # Every glyph, including M, N and W, uses the same cell in both rows.
    points = tuple(
        (i * PITCH + x, y)
        for i, ch in enumerate(word)
        for y, row in enumerate(ROWS[ch])
        for x in range(GLYPH_WIDTH)
        if int(row) & (1 << (GLYPH_WIDTH - 1 - x))
    )
    return max(0, len(word) * PITCH - 1), points


def write(frame, word, top, ink, index=0, count=1):
    width, points = lettering(word)
    extra = width - WIDTH
    if extra <= 0:
        x0 = -extra//2
    elif extra <= 8:
        # Pan short overflows gently, holding both ends for legibility.
        progress = 1 - abs(2*index/count - 1)
        x0 = -round(extra * min(1, max(0, (progress-.2)/.6)))
    else:
        # Include three dark columns between repetitions of long names.
        x0 = -round(index*(width+3)/count)
    for x,y in points:
        col=x+x0
        if extra > 8:
            col %= width+3
        if 0 <= col < WIDTH:
            frame.putpixel((13+col,top+y),ink)


def label(frame, agent, state, index, count):
    word = 'AGENT' if agent=='default' else agent.upper()
    if count==1:
        word=COMPACT.get(agent,word)
        assert len(word)<=5
    write(frame, word, 2, 64, index, count)
    write(frame, STATUS[state][0], 9, 65)
