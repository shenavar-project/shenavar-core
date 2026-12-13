#!/usr/bin/env python3
"""Office-only smoke test of the real Elm-o-Sanat login + one read-only postback.

Run at the office:  python3 -I scripts/office-check.py
It prompts for username and password (not echoed), never prints or stores the password,
cookie values or viewstate, and only issues the read-only "View" postback on eosDayWork.aspx.
It mirrors docs/elmosanat-real-api.md so the Rust adapter can follow the same steps.

With --capture-requests it also captures what editing and withdrawing a pending request need
(never seen yet): it searches the open requests of the punch and leave archives and selects
the first row of each (the grid posts back on a row click; that only shows the request), and
saves each answer sanitized. Then it offers to press «حذف» on one pending request, only if you
type its id: file a throwaway request in the system first, and give its id. Nothing else is
sent.
"""
import getpass, hashlib, html.parser, json, os, pathlib, re, ssl, sys, urllib.parse, urllib.request

# The old system's address (it names no default): `ELMO_BASE_URL=https://… make office-check`.
BASE = os.environ.get("ELMO_BASE_URL", "").rstrip("/") or sys.exit("set ELMO_BASE_URL to the old system's address")
ROOT = pathlib.Path(__file__).resolve().parent.parent
INTERMEDIATE = ROOT / "crates/provider-elmosanat/certs/certum-dv-tls-g2-r39-ca.pem"
OUT = ROOT / "fixtures/elmosanat-html"
FA = str.maketrans("۰۱۲۳۴۵۶۷۸۹", "0123456789")


class Form(html.parser.HTMLParser):
    """Collects named <input>/<select> values of the first form, like a browser would post them."""

    def __init__(self):
        super().__init__()
        self.fields, self.select = {}, None

    def handle_starttag(self, tag, a):
        a = dict(a)
        if tag == "input" and a.get("name") and a.get("type", "text") not in ("submit", "button", "image"):
            if a.get("type") in ("radio", "checkbox") and "checked" not in a:
                return
            self.fields[a["name"]] = a.get("value", "")
        elif tag == "select" and a.get("name"):
            self.select = a["name"]
            self.fields.setdefault(self.select, "")
        elif tag == "option" and self.select and ("selected" in a or not self.fields[self.select]):
            self.fields[self.select] = a.get("value", "")

    def handle_endtag(self, tag):
        if tag == "select":
            self.select = None


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


class Jar(dict):
    """One value per cookie name, the latest set, as the Rust client keeps them (`Jar` in
    provider-elmosanat). The office FortiGate sets `FGTServer` twice; a full cookie jar sends
    both back, which can land the login on another backend than its session (1405/08/16)."""

    def take(self, headers):
        for v in headers.get_all("Set-Cookie") or []:
            name, _, value = v.split(";", 1)[0].strip().partition("=")
            if name:
                self[name] = value

    def header(self):
        return "; ".join(f"{k}={v}" for k, v in self.items())


def client():
    ctx = ssl.create_default_context()
    ctx.load_verify_locations(cafile=str(INTERMEDIATE))
    opener = urllib.request.build_opener(urllib.request.HTTPSHandler(context=ctx), NoRedirect)
    opener.jar = Jar()
    return opener, opener.jar


def call(opener, method, path, data=None):
    body = urllib.parse.urlencode(data).encode() if data is not None else None
    req = urllib.request.Request(BASE + path, data=body, method=method)
    if body is not None:
        req.add_header("Content-Type", "application/x-www-form-urlencoded")
    if opener.jar:
        req.add_header("Cookie", opener.jar.header())
    try:
        with opener.open(req, timeout=30) as r:
            opener.jar.take(r.headers)
            return r.status, r.headers, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:  # 302 lands here because redirects are not followed
        opener.jar.take(e.headers)
        return e.code, e.headers, e.read().decode("utf-8", "replace")


def form_of(page):
    p = Form()
    p.feed(page)
    return p.fields


def eos_encode(pw):
    out = []
    for i, ch in enumerate(pw):
        c = ch.encode("cp1256")[0] ^ (0x1F * (i + 1))
        if c not in (10, 13):
            out.append(chr(c))
    return "".join(out)


def eos_hash(pw):
    return hashlib.sha256(pw.encode("utf-8")).hexdigest().upper()


def scrub(page):
    page = re.sub(r'(id="(?:__VIEWSTATE|__EVENTVALIDATION|__VIEWSTATEGENERATOR)"[^>]*value=")[^"]*"', r'\1SANITIZED"', page)
    page = re.sub(r'(value=")[^"]*("[^>]*id="(?:__VIEWSTATE|__EVENTVALIDATION|__VIEWSTATEGENERATOR)")', r"\1SANITIZED\2", page)
    page = re.sub(r'(id="ctl00_lblName"[^>]*>)[^<]*', r"\1کاربر نمونه", page)
    page = re.sub(r'(id="ctl00_lblPerno"[^>]*>)[^<]*', r"\1۹۹۹", page)
    page = re.sub(r'(name="txtUserName"[^>]*value=")[^"]*"', r'\g<1>999"', page)
    return re.sub(r'((?:src|href)="[^"?]*)\?[^"]*"', r'\1?SANITIZED"', page)


# The archives with a delete button on a selected row (edit too on the leave list).
ARCHIVES = [
    ("/eosWinkartWeb/ioList.aspx", "ctl00$ContentPlaceHolder1$grdIOrequest", "ioList"),
    ("/eosWinkartWeb/vacationList.aspx", "ctl00$ContentPlaceHolder1$grdVacationList", "vacationList"),
]
DELETE = "ctl00$ContentPlaceHolder1$btnDelete"


def postback(opener, path, page, target, argument="", extra=None):
    fields = form_of(page)
    fields.update(extra or {})
    fields.update({"__EVENTTARGET": target, "__EVENTARGUMENT": argument})
    return call(opener, "POST", path, fields)


def grid_rows(page, grid):
    """`(index, body)` of the data rows of `grid` (its UniqueID), the selected one too
    (`rgRow rgSelectedRow`); not the rows of the page's other grids (the comments)."""
    client = re.escape(grid.replace("$", "_"))
    return re.findall(rf'<tr class="rg(?:Alt)?Row[^"]*" id="{client}_ctl00__(\d+)"[^>]*>(.*?)</tr>', page, flags=re.S)


def open_requests(page, grid):
    """`(id, cells)` of each grid row: the id from the last hidden numeric cell, and the shown
    dates, times and short words (never a free-text note)."""
    out = []
    for _, body in grid_rows(page, grid):
        cells = re.findall(r"<td([^>]*)>(.*?)</td>", body, flags=re.S)
        clean = lambda t: re.sub(r"\s+", " ", re.sub(r"<[^>]+>", "", t)).replace("&nbsp;", "").strip()
        hidden = [clean(t).translate(FA) for a, t in cells if "display:none" in a]
        shown = [clean(t) for a, t in cells if "display:none" not in a]
        rid = next((h for h in reversed(hidden) if h.isdigit() and len(h) >= 4), "?")
        out.append((rid, [c for c in shown if c and len(c) <= 30]))
    return out


def capture_requests(opener, report):
    """Selects the first open request of each archive and saves the answers; deletes one on request."""
    import datetime
    today = datetime.date.today()
    for path, grid, name in ARCHIVES:
        out = report.setdefault("capture", {}).setdefault(name, {})
        _, _, page = call(opener, "GET", path)
        _, _, page = postback(opener, path, page, "ctl00$ContentPlaceHolder1$btnSearchRequest", extra={
            # Jalali year back and forth is too wide to type here; the server takes any range.
            "ctl00$ContentPlaceHolder1$txtbeginDate": "1405/01/01",
            "ctl00$ContentPlaceHolder1$txtEndDate": "1406/12/29",
            "ctl00$ContentPlaceHolder1$ddlSerachKind": "1",  # new and in progress
        })
        rows = grid_rows(page, grid)
        out["open_rows"] = len(rows)
        OUT.joinpath(f"{name}.open.post.html").write_text(scrub(page), encoding="utf-8")
        if not rows:
            out["note"] = "no open request to select: file one in the system and run again"
            continue
        index = rows[0][0]
        status, _, selected = postback(opener, path, page, grid, f"RowClick;{index}")
        file = f"{name}.select-row.post.html"
        OUT.joinpath(file).write_text(scrub(selected), encoding="utf-8")
        out["select_row"] = {"status": status, "saved": f"fixtures/elmosanat-html/{file}",
                             "has_delete": "btnDelete" in selected and 'name="' + DELETE + '"' in selected,
                             "has_edit": 'name="ctl00$ContentPlaceHolder1$btnEdit"' in selected}
        out["selected_page"] = selected
    for path, grid, name in ARCHIVES:
        selected = report["capture"][name].pop("selected_page", None)
        if selected is None:
            continue
        print(f"\n{name}: the selected request's page is saved. Open requests (the id is a hidden column):")
        for rid, cells in open_requests(selected, grid):
            print(f"  id {rid:>8} | " + " | ".join(cells))
        print("To capture a delete, type the id of a throwaway request you filed for it, or press Enter to skip.")
        wanted = input("  id to delete: ").strip()
        if not wanted:
            continue
        wanted = wanted.translate(FA)
        index = next((i for i, rid in zip((i for i, _ in grid_rows(selected, grid)), open_requests(selected, grid))
                      if rid[0] == wanted), None)
        if index is None:
            print("  not in the open requests shown; skipped")
            continue
        _, _, chosen = postback(opener, path, selected, grid, f"RowClick;{index}")
        selected_rows = [b for _, b in re.findall(
            rf'<tr class="(rg(?:Alt)?Row rgSelectedRow)" id="{re.escape(grid.replace("$", "_"))}_ctl00__\d+"[^>]*>(.*?)</tr>',
            chosen, flags=re.S)]
        if not any(f">{wanted}<" in b.translate(FA) for b in selected_rows):
            print("  the selected row isn't that request; skipped")
            continue
        if input(f"  press «حذف» on request {wanted} in the real system? type yes: ").strip() != "yes":
            continue
        status, _, answer = postback(opener, path, chosen, DELETE)
        file = f"{name}.delete.post.html"
        OUT.joinpath(file).write_text(scrub(answer), encoding="utf-8")
        report["capture"][name]["delete"] = {"status": status, "saved": f"fixtures/elmosanat-html/{file}",
                                             "id_still_listed": f">{wanted}<" in answer.translate(FA)}


def main():
    user = input("Elm-o-Sanat username: ").strip()
    pw = getpass.getpass("Password (not shown, not stored): ")
    opener, jar = client()
    report = {}

    status, _, page = call(opener, "GET", "/eosLogin.aspx")
    report["login_get"] = status
    fields = form_of(page)

    q = urllib.parse.urlencode({"methodName": "GetUserEncryptionType", "userName": user, "isChangingDb": "false"})
    _, _, body = call(opener, "GET", "/Handlers/SecurityManager.ashx?" + q)
    user_type = json.loads(body)
    _, _, body = call(opener, "GET", "/Handlers/SecurityManager.ashx?methodName=GetSystemEncryptionType")
    system_type = json.loads(body)
    report["user_encryption"] = {"Success": user_type.get("Success"), "Result": user_type.get("Result"),
                                 "Message": user_type.get("Message")}
    report["system_encryption"] = system_type

    enc = lambda t: eos_encode(pw) if t == 0 else eos_hash(pw)
    fields.update({
        "txtUserName": user,
        "encryptedPass": enc(user_type.get("Result")) if user_type.get("Success") else "",
        "encryptedNewPass": enc(system_type),
        "submitClicked": "true",
    })
    status, headers, page = call(opener, "POST", "/eosLogin.aspx", fields)
    location = headers.get("Location", "")
    report["login_post"] = {"status": status, "location": location, "cookie_names": sorted(jar)}
    ok = status == 302 and "eosWinkartWeb" in location
    if not ok:
        # Beside the committed capture, not over it.
        OUT.joinpath("eosLogin.post-failed.new.html").write_text(scrub(page), encoding="utf-8")
        report["login_post"]["saved"] = "fixtures/elmosanat-html/eosLogin.post-failed.new.html"
        report["login_post"]["page_text"] = re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", re.sub(
            r"<(script|style)[^>]*>.*?</\1>", " ", page, flags=re.S)))[:400]
        print(json.dumps(report, ensure_ascii=False, indent=1))
        return 1

    status, _, page = call(opener, "GET", "/eosWinkartWeb/eosDayWork.aspx")
    fields = form_of(page)
    fields.update({
        "ctl00$ContentPlaceHolder1$txtbeginDate": "1405/07/01",
        "ctl00$ContentPlaceHolder1$txtEndDate": "1405/07/25",
        "__EVENTTARGET": "ctl00$ContentPlaceHolder1$btnSubmit",
        "__EVENTARGUMENT": "",
    })
    status, _, page = call(opener, "POST", "/eosWinkartWeb/eosDayWork.aspx", fields)
    rows = re.findall(r'<tr class="rg(?:Alt)?Row"', page)
    dates = [d.translate(FA) for d in re.findall(r"[۰-۹]{4}/[۰-۹]{2}/[۰-۹]{2}", page)]
    report["day_work_post"] = {"status": status, "rows": len(rows), "first": dates[:1], "last": dates[-1:]}

    if "--capture-requests" in sys.argv:
        capture_requests(opener, report)

    status, headers, _ = call(opener, "GET", "/eosLogin.aspx")  # what the logout link does
    report["logout_get"] = status
    status, headers, _ = call(opener, "GET", "/eosWinkartWeb/eosDayWork.aspx")
    report["after_logout"] = {"status": status, "location": headers.get("Location", "")}

    print(json.dumps(report, ensure_ascii=False, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
