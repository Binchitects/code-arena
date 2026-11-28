# A notebook's kernel: the Python program Code Arena starts for each notebook, which runs the cells it is sent and
# says what they print, show and give back, as Jupyter's kernel does.
#
# It reads a cell a line at a time ({"run", "code"}) from its own copy of stdin, and answers on its own copy of
# stdout with a JSON line for each thing that happens, each naming its run: "start" {count}, "stream" {name, text},
# "display_data" and "execute_result" {data, metadata} (the richest forms of a value as Jupyter's mime bundle),
# "error" {ename, evalue, traceback}, and "done" {count, ok}. What programs write to fd 1 and 2 themselves
# (os.system, C code) is read from a pipe of its own and said as the running cell's stdout, all of it before the
# cell's "done". The variables stay between cells. SIGINT stops the cell running (KeyboardInterrupt) and is ignored
# between cells.
import ast, base64, codecs, io, json, linecache, os, signal, sys, threading, traceback, warnings

requests = os.fdopen(os.dup(0), "r", encoding="utf-8")
events = os.fdopen(os.dup(1), "w", encoding="utf-8")
null = os.open(os.devnull, os.O_RDONLY)
os.dup2(null, 0)
raw_in, raw_out = os.pipe()
os.dup2(raw_out, 1)
os.dup2(raw_out, 2)
os.close(raw_out)
sys.stdin = open(os.devnull, encoding="utf-8")
warnings.filterwarnings("ignore", message=".*non-interactive.*")
warnings.filterwarnings("ignore", message=".*FigureCanvasAgg.*")
scope = {"__name__": "__main__", "__builtins__": __builtins__}
sys.path.insert(0, os.getcwd())
run = None
count = 0
running = False
OURS = "<string>"


def interrupted(_signum, _frame):
    # Only a cell is stopped: between cells (reading, saying what happened) the kernel goes on.
    if running:
        raise KeyboardInterrupt


signal.signal(signal.SIGINT, interrupted)


said = threading.Lock()


def send(kind, **fields):
    fields["type"] = kind
    fields["run"] = run
    line = json.dumps(fields) + "\n"
    with said:
        events.write(line)
        events.flush()


# Written after a cell to the programs' pipe: once it is read back, all they wrote before it was said.
MARK = b"\x00arena-kernel-drained\x00"
drained = threading.Event()


def raw():
    decode = codecs.getincrementaldecoder("utf-8")(errors="replace")
    held = b""
    while True:
        chunk = os.read(raw_in, 65536)
        if not chunk:
            return
        held += chunk
        while True:
            at = held.find(MARK)
            if at < 0:
                break
            text = decode.decode(held[:at])
            held = held[at + len(MARK):]
            if text:
                send("stream", name="stdout", text=text)
            drained.set()
        # What could be the start of the mark waits for the next read.
        keep = 0
        for n in range(min(len(MARK) - 1, len(held)), 0, -1):
            if MARK.startswith(held[-n:]):
                keep = n
                break
        text = decode.decode(held[: len(held) - keep])
        held = held[len(held) - keep:]
        if text:
            send("stream", name="stdout", text=text)


threading.Thread(target=raw, daemon=True).start()


def drain():
    drained.clear()
    try:
        os.write(2, MARK)
    except OSError:
        return
    drained.wait(2)


class Stream(io.TextIOBase):
    def __init__(self, name):
        self.name = name

    def writable(self):
        return True

    def write(self, text):
        if text:
            send("stream", name=self.name, text=str(text))
        return len(text)


sys.stdout = Stream("stdout")
sys.stderr = Stream("stderr")

RICH = (
    ("_repr_html_", "text/html"),
    ("_repr_markdown_", "text/markdown"),
    ("_repr_svg_", "image/svg+xml"),
    ("_repr_png_", "image/png"),
    ("_repr_jpeg_", "image/jpeg"),
    ("_repr_latex_", "text/latex"),
    ("_repr_json_", "application/json"),
)


def bundle(value):
    data = {}
    if not isinstance(value, type):
        try:
            got = value._repr_mimebundle_() if hasattr(value, "_repr_mimebundle_") else None
            if isinstance(got, tuple):
                got = got[0]
            if isinstance(got, dict):
                data.update(got)
        except Exception:
            pass
        for method, mime in RICH:
            if mime in data:
                continue
            try:
                got = getattr(value, method)() if hasattr(value, method) else None
            except Exception:
                got = None
            if isinstance(got, tuple):
                got = got[0]
            if got is None:
                continue
            data[mime] = got
    for mime, got in list(data.items()):
        if isinstance(got, bytes):
            data[mime] = base64.b64encode(got).decode("ascii")
        elif mime != "application/json" and not isinstance(got, str):
            data[mime] = str(got)
    try:
        data["text/plain"] = repr(value)
    except Exception as e:
        data["text/plain"] = f"<{type(value).__name__}: repr failed: {e}>"
    return data


def display(*values, **_):
    for value in values:
        send("display_data", data=bundle(value), metadata={})


scope["display"] = display


def plots():
    plt = sys.modules.get("matplotlib.pyplot")
    if plt is None:
        return
    for num in plt.get_fignums():
        figure = plt.figure(num)
        out = io.BytesIO()
        figure.savefig(out, format="png", dpi=100, bbox_inches="tight")
        send("display_data", data={"image/png": base64.b64encode(out.getvalue()).decode("ascii"), "text/plain": repr(figure)}, metadata={})
    plt.close("all")


def ours(tb):
    # The kernel's own frames are left out of a cell's traceback.
    # Those before the cell's (the exec) and those after it (the Interrupt's signal handler, where a
    # KeyboardInterrupt is raised).
    while tb is not None and tb.tb_frame.f_code.co_filename == OURS:
        tb = tb.tb_next
    last, at = None, tb
    while at is not None:
        if at.tb_frame.f_code.co_filename != OURS:
            last = at
        at = at.tb_next
    if last is not None:
        last.tb_next = None
    return tb


while True:
    try:
        line = requests.readline()
    except KeyboardInterrupt:
        continue
    if not line:
        break
    try:
        request = json.loads(line)
    except ValueError:
        continue
    run = request.get("run")
    code = request.get("code", "")
    count += 1
    name = f"Cell In[{count}]"
    linecache.cache[name] = (len(code), None, code.splitlines(True), name)
    send("start", count=count)
    ok = True
    try:
        running = True
        tree = ast.parse(code, name, "exec")
        last = tree.body.pop() if tree.body and isinstance(tree.body[-1], ast.Expr) else None
        exec(compile(tree, name, "exec"), scope)
        if last is not None:
            value = eval(compile(ast.Expression(last.value), name, "eval"), scope)
            running = False
            # A last line ending with ; shows nothing, as in Jupyter.
            if value is not None and not code.rstrip().endswith(";"):
                scope["_"] = value
                send("execute_result", count=count, data=bundle(value), metadata={})
    except BaseException as e:
        running = False
        ok = False
        if isinstance(e, SystemExit) and e.code in (None, 0):
            ok = True
        else:
            tb = None if isinstance(e, SyntaxError) else ours(e.__traceback__)
            # A line each, without its line end, as Jupyter's kernel gives a traceback.
            lines = "".join(traceback.format_exception(type(e), e, tb)).rstrip("\n").split("\n")
            send("error", ename=type(e).__name__, evalue=str(e), traceback=lines)
    running = False
    drain()
    try:
        plots()
    except Exception as e:
        send("stream", name="stderr", text=f"(the plot could not be shown: {e})\n")
    send("done", count=count, ok=ok)
    run = None
