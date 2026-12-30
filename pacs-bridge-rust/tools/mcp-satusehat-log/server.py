#!/usr/bin/env python3
"""MCP stdio server: periksa log & error sinkronisasi SATUSEHAT di RIS (hemat token).

Tool yang disediakan (keluaran ringkas, bukan dump ribuan baris log):
  satusehat_errors         - kelompok log gagal (jumlah, pola pesan, contoh record, cause + saran)
  satusehat_log_search     - cari baris log (RM / regno / nama / UUID resource / kata kunci pesan)
  satusehat_status         - ringkasan jumlah terkirim / gagal / menunggu per resource
  satusehat_worker_runs    - event worker cron (audit log) terbaru
  satusehat_nik_not_found  - log NIK tidak ditemukan pasien/nakes (No. KTP/NIK, RM, eselon)

Konfigurasi (environment):
  PACS_BRIDGE_URL       default http://10.4.0.10
  PACS_BRIDGE_KEY       X-API-Key bridge; bila kosong dibaca dari berkas key
  PACS_BRIDGE_KEY_FILE  default ~/.pacs-bridge-key (baris pertama = key)

Menyimpan key tanpa prompt VS Code:
  python server.py --save-key <X-API-Key>   (ditulis ke ~/.pacs-bridge-key)

Tanpa dependency eksternal: hanya standard library Python 3.
Uji cepat tanpa MCP:  python server.py --check
                      python server.py --call satusehat_errors {"days":3,"limit":5}
"""

import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request

BASE_URL = os.environ.get("PACS_BRIDGE_URL", "http://10.4.0.10").rstrip("/")
KEY_FILE = os.environ.get(
    "PACS_BRIDGE_KEY_FILE", os.path.join(os.path.expanduser("~"), ".pacs-bridge-key")
)
TIMEOUT = float(os.environ.get("PACS_BRIDGE_TIMEOUT", "90"))
PROTOCOL_VERSION = "2024-11-05"


def key_source():
    """Kembalikan (key, sumber) tanpa pernah mencetak nilai key."""
    env_value = os.environ.get("PACS_BRIDGE_KEY", "").strip()
    if env_value:
        return env_value, "env"
    try:
        with open(KEY_FILE, encoding="utf-8") as handle:
            for line in handle:
                value = line.strip()
                if value:
                    return value, "file " + KEY_FILE
    except OSError:
        return "", ""
    return "", "file kosong " + KEY_FILE


def api_get(path, params):
    api_key, source = key_source()
    if not api_key:
        raise RuntimeError(
            "X-API-Key bridge belum ada. Jalankan: python tools/mcp-satusehat-log/server.py "
            "--save-key <X-API-Key>  (atau set env PACS_BRIDGE_KEY)."
        )
    clean = {key: value for key, value in params.items() if value not in (None, "")}
    url = BASE_URL + path
    if clean:
        url += "?" + urllib.parse.urlencode(clean)
    request = urllib.request.Request(
        url, headers={"X-API-Key": api_key, "Accept": "application/json"}
    )
    try:
        with urllib.request.urlopen(request, timeout=TIMEOUT) as response:
            return json.loads(response.read().decode("utf-8", "replace"))
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", "replace").strip().replace("\n", " ")[:240]
        raise RuntimeError("HTTP {} {} {}".format(exc.code, path, body))
    except urllib.error.URLError as exc:
        raise RuntimeError("Tidak bisa menghubungi {}: {}".format(BASE_URL, exc.reason))


def clip(value, size):
    text = " ".join(str(value or "").split())
    return text if len(text) <= size else text[:size] + "..."


def record_label(sample):
    parts = []
    for key in ("rm", "regno", "nama", "detail"):
        value = sample.get(key)
        if value:
            parts.append(str(value))
    label = " / ".join(parts)
    if sample.get("id") is not None:
        label += " (#{})".format(sample.get("id"))
    return label


def num(value):
    return "-" if value in (None, 0) else value


def tool_errors(args):
    data = api_get(
        "/satusehat/log/errors",
        {
            "resource": args.get("resource"),
            "days": args.get("days", 7),
            "limit": args.get("limit", 12),
        },
    )
    items = data.get("items") or []
    if not items:
        return "Tidak ada log gagal (resource={}, {} hari terakhir).".format(
            data.get("resource"), data.get("days")
        )
    lines = [
        "{} grup gagal | resource={} | {} hari | total {} baris gagal".format(
            data.get("groups"), data.get("resource"), data.get("days"), data.get("failed")
        )
    ]
    for index, item in enumerate(items, 1):
        lines.append(
            "{}. [{}] {}x / {} record | http={} | cause={} | terakhir={}".format(
                index,
                item.get("resource"),
                item.get("count"),
                item.get("records"),
                num(item.get("http_status")),
                item.get("cause"),
                (item.get("last_seen") or "")[:16],
            )
        )
        pattern = clip(item.get("pattern"), 170)
        lines.append("   pola: " + (pattern or "(kosong)"))
        if item.get("hint"):
            lines.append("   saran: " + str(item.get("hint")))
        samples = [record_label(sample) for sample in (item.get("samples") or [])[:3]]
        samples = [text for text in samples if text]
        if samples:
            lines.append("   contoh-record: " + " ; ".join(samples))
    lines.append(
        'Lanjut: satusehat_log_search(q="<RM|regno|uuid>") untuk detail 1 record, '
        "atau pacs:sync-* --dry-run di server sebelum kirim ulang."
    )
    return "\n".join(lines)


def tool_log_search(args):
    limit = int(args.get("limit", 25))
    data = api_get(
        "/satusehat/log",
        {
            "resource": args.get("resource"),
            "status": args.get("status"),
            "q": args.get("q"),
            "limit": limit,
        },
    )
    items = data.get("items") or []
    summary = data.get("summary") or {}
    if not items:
        return "Tidak ada log cocok (resource={}, status={}, q={}).".format(
            args.get("resource") or "semua",
            args.get("status") or "semua",
            args.get("q") or "-",
        )
    lines = [
        "{} baris (berhasil {}, gagal {}) | resource={} | q={}".format(
            len(items),
            summary.get("success", 0),
            summary.get("failed", 0),
            args.get("resource") or "semua",
            args.get("q") or "-",
        )
    ]
    for item in items:
        who = " / ".join(
            str(value)
            for value in (item.get("rm"), item.get("regno"), item.get("nama"), item.get("detail"))
            if value
        )
        message = clip(item.get("message"), 180)
        ref = (item.get("ref_id") or "")[:8]
        lines.append(
            "{} | {} | {} | {} | http={} | {} | {}{}".format(
                (item.get("ts") or "")[:19],
                item.get("resource"),
                who or "-",
                item.get("action") or "-",
                num(item.get("http_status")),
                item.get("status"),
                message,
                " | ref=" + ref if ref else "",
            )
        )
    return "\n".join(lines)


def tool_status(args):
    data = api_get("/satusehat/summary", {})
    auto = data.get("auto") or {}
    lines = [
        "ringkasan {} | auto={} | simrs={}".format(
            data.get("generated_at"),
            auto.get("enabled"),
            auto.get("simrs_configured"),
        )
    ]
    for row in data.get("resources") or []:
        lines.append(
            "{} [{}]: terkirim={} gagal={} menunggu={} total={}".format(
                row.get("label"),
                row.get("key"),
                row.get("sent"),
                row.get("failed"),
                row.get("waiting"),
                row.get("total"),
            )
        )
    kfa = data.get("kfa") or {}
    lines.append(
        "KFA: mapped={} unmapped={} waiting_kfa={} master_total={}".format(
            kfa.get("mapped"), kfa.get("unmapped"), kfa.get("waiting_kfa"), kfa.get("master_total")
        )
    )
    return "\n".join(lines)


def tool_nik_not_found(args):
    days = int(args.get("days", 30))
    data = api_get("/satusehat/nik-not-found", {"days": days})
    window = data.get("window") or {}
    items = data.get("items") or []
    jenis = str(args.get("jenis") or "").strip().lower()
    if jenis == "pasien":
        items = [item for item in items if not item.get("is_nakes")]
    elif jenis == "nakes":
        items = [item for item in items if item.get("is_nakes")]
    status = str(args.get("status") or "").strip().upper()
    if status:
        items = [item for item in items if str(item.get("status") or "").upper() == status]
    needle = str(args.get("q") or "").strip().lower()
    if needle:
        items = [
            item
            for item in items
            if needle
            in " ".join(
                str(item.get(key) or "")
                for key in ("nama", "no_rm", "no_nik", "eselon", "status", "message")
            ).lower()
        ]
    limit = max(1, min(500, int(args.get("limit", 25))))
    shown = items[:limit]
    nakes = sum(1 for item in items if item.get("is_nakes"))
    without_nik = sum(1 for item in items if not str(item.get("no_nik") or "").strip())
    lines = [
        "{} catatan NIK tidak ditemukan | periode {} s/d {} ({} hari) | pasien={} nakes={} | tanpa-NIK={}".format(
            len(items),
            window.get("from") or "-",
            window.get("to") or "-",
            window.get("days") or days,
            len(items) - nakes,
            nakes,
            without_nik,
        )
    ]
    if not shown:
        lines.append("Tidak ada catatan cocok (jenis={}, q={}).".format(jenis or "semua", args.get("q") or "-"))
        return "\n".join(lines)
    for item in shown:
        lines.append(
            "{} | {} | rm={} | nik={} | {} | {} | {} | eselon={}".format(
                (item.get("logged_at") or "")[:19],
                "NAKES" if item.get("is_nakes") else "PASIEN",
                item.get("no_rm") or "-",
                item.get("no_nik") or "(kosong)",
                item.get("status") or "-",
                clip(item.get("nama"), 45) or "-",
                clip(item.get("message"), 120),
                item.get("eselon") or "-",
            )
        )
    if len(items) > len(shown):
        lines.append("... {} catatan lain (naikkan limit atau pakai q=)".format(len(items) - len(shown)))
    return "\n".join(lines)


def tool_worker_runs(args):
    limit = int(args.get("limit", 10))
    data = api_get("/satusehat/log", {"resource": "worker", "limit": limit})
    items = data.get("items") or []
    if not items:
        return "Belum ada event worker SATUSEHAT di audit log."
    lines = ["{} event worker terbaru".format(len(items))]
    for item in items:
        lines.append(
            "{} | {} | {} | {}".format(
                (item.get("ts") or "")[:19],
                item.get("action") or "-",
                item.get("status"),
                clip(item.get("message"), 200),
            )
        )
    return "\n".join(lines)


TOOL_HANDLERS = {
    "satusehat_errors": tool_errors,
    "satusehat_log_search": tool_log_search,
    "satusehat_status": tool_status,
    "satusehat_worker_runs": tool_worker_runs,
    "satusehat_nik_not_found": tool_nik_not_found,
}

TOOLS = [
    {
        "name": "satusehat_errors",
        "description": (
            "Kelompokkan log GAGAL kirim SATUSEHAT per pola pesan: jumlah, jumlah record, "
            "HTTP status, contoh record (RM/regno), dugaan penyebab (cause) dan saran perbaikan. "
            "Pakai ini PERTAMA saat mendiagnosis error (keluaran kecil, hemat token) sebelum "
            "mencari record tertentu."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "resource": {
                    "type": "string",
                    "description": "Filter resource: e-resume, immunization, prognas-tb, medication, medication_statement, hiv-register, gizi, radiologi (kosong = semua).",
                },
                "days": {
                    "type": "integer",
                    "description": "Jumlah hari ke belakang (0 = semua log). Default 7.",
                },
                "limit": {
                    "type": "integer",
                    "description": "Maksimal grup yang dikembalikan (1-100). Default 12.",
                },
            },
        },
    },
    {
        "name": "satusehat_log_search",
        "description": (
            "Cari baris log pengiriman SATUSEHAT (log per record + event worker), satu baris per "
            "kejadian. Cocokkan sebagian kata dari No. RM, regno/nota, nama pasien, detail "
            "(nama obat/tindakan/diet), pesan error, atau UUID resource (ref=8 karakter pertama)."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "q": {"type": "string", "description": "Kata kunci: No. RM, regno, nama pasien, nama obat, UUID resource, atau potongan pesan."},
                "resource": {"type": "string", "description": "Filter resource (kosong = semua)."},
                "status": {"type": "string", "description": "success atau failed (kosong = keduanya)."},
                "limit": {"type": "integer", "description": "Jumlah baris (1-500). Default 25."},
            },
        },
    },
    {
        "name": "satusehat_status",
        "description": (
            "Ringkasan jumlah resource SATUSEHAT yang sudah terkirim / gagal / menunggu per jenis "
            "(Composition, Immunization, Medication*, ServiceRequest gizi, KFA, dll)."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "satusehat_worker_runs",
        "description": "Event worker cron SATUSEHAT terbaru dari audit log (satusehat.send, *.auto_sync).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "limit": {"type": "integer", "description": "Jumlah event (1-50). Default 10."},
            },
        },
    },
    {
        "name": "satusehat_nik_not_found",
        "description": (
            "Log NIK tidak ditemukan (log NIK & KTP): kegagalan resolve Patient/Practitioner IHS "
            "untuk pasien dan nakes, tiap baris memuat No. KTP/NIK, No. RM, eselon/penjamin, "
            "status, pesan, dan waktu. Dipakai untuk bukti/laporan ke Kemenkes."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "days": {
                    "type": "integer",
                    "description": "Rentang hari ke belakang (1-365). Default 30.",
                },
                "jenis": {
                    "type": "string",
                    "description": "Filter jenis: pasien atau nakes (kosong = keduanya).",
                },
                "status": {
                    "type": "string",
                    "description": "Filter status: NIK_NOT_FOUND, NIK_NOT_FOUND_MPI, NIK_KOSONG, INVALID_NIK, INCOMPLETE_DEMOGRAPHICS (kosong = semua).",
                },
                "q": {
                    "type": "string",
                    "description": "Kata kunci: nama, No. RM, No. KTP/NIK, eselon, status, atau potongan pesan.",
                },
                "limit": {
                    "type": "integer",
                    "description": "Jumlah baris ditampilkan (1-500). Default 25.",
                },
            },
        },
    },
]


def handle_request(message):
    method = message.get("method")
    params = message.get("params") or {}
    if method == "initialize":
        version = params.get("protocolVersion") or PROTOCOL_VERSION
        return {
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "pacs-satusehat-log", "version": "1.0.0"},
            "instructions": (
                "Server log SATUSEHAT RIS. Mulai dari satusehat_errors untuk melihat pola error "
                "(hemat token), lanjut satusehat_log_search untuk record tertentu, dan "
                "satusehat_nik_not_found untuk log NIK & KTP pasien/nakes."
            ),
        }
    if method in ("notifications/initialized", "notifications/cancelled"):
        return None
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "tools/call":
        name = params.get("name")
        arguments = params.get("arguments") or {}
        handler = TOOL_HANDLERS.get(name)
        if handler is None:
            return {
                "content": [{"type": "text", "text": "Tool tidak dikenal: {}".format(name)}],
                "isError": True,
            }
        try:
            return {"content": [{"type": "text", "text": handler(arguments)}], "isError": False}
        except Exception as exc:  # noqa: BLE001
            return {"content": [{"type": "text", "text": "Gagal: {}".format(exc)}], "isError": True}
    raise ValueError("method tidak didukung: {}".format(method))


def write_message(payload):
    sys.stdout.write(json.dumps(payload, ensure_ascii=True) + "\n")
    sys.stdout.flush()


def serve():
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            message = json.loads(line)
        except ValueError as exc:
            write_message(
                {"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": str(exc)}}
            )
            continue
        if "id" not in message:
            try:
                handle_request(message)
            except Exception as exc:  # noqa: BLE001
                print("notifikasi gagal: {}".format(exc), file=sys.stderr)
            continue
        try:
            result = handle_request(message)
            write_message({"jsonrpc": "2.0", "id": message["id"], "result": result})
        except Exception as exc:  # noqa: BLE001
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": message["id"],
                    "error": {"code": -32603, "message": str(exc)},
                }
            )


def save_key(value):
    value = value.strip()
    if not value:
        raise SystemExit("key kosong")
    with open(KEY_FILE, "w", encoding="utf-8") as handle:
        handle.write(value + "\n")
    try:
        os.chmod(KEY_FILE, 0o600)
    except OSError:
        pass
    return KEY_FILE


def check():
    api_key, source = key_source()
    lines = [
        "url   : " + BASE_URL,
        "key   : " + (("ada (" + source + ")") if api_key else "BELUM ADA (jalankan --save-key)"),
    ]
    if not api_key:
        print("\n".join(lines))
        return 1
    try:
        lines.append(tool_status({}))
    except RuntimeError as exc:
        lines.append("gagal: " + str(exc))
        print("\n".join(lines))
        return 1
    print("\n".join(lines))
    return 0


def main():
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if len(sys.argv) >= 2 and sys.argv[1] == "--check":
        raise SystemExit(check())
    if len(sys.argv) >= 3 and sys.argv[1] == "--save-key":
        print("key disimpan di " + save_key(sys.argv[2]))
        return
    if len(sys.argv) >= 3 and sys.argv[1] == "--call":
        name = sys.argv[2]
        arguments = json.loads(sys.argv[3]) if len(sys.argv) > 3 else {}
        print(TOOL_HANDLERS[name](arguments))
        return
    if len(sys.argv) >= 2 and sys.argv[1] == "--tools":
        print(json.dumps(TOOLS, indent=2, ensure_ascii=True))
        return
    serve()


if __name__ == "__main__":
    main()
