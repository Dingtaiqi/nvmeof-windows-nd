# SPDX-License-Identifier: Apache-2.0
"""Compare the checked-in Rust ABI with types compiled from the pinned Windows SDK."""
import argparse
import difflib
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory


FFI = Path(__file__).resolve().parents[2] / "rust/nd-transport/src/ffi.rs"
INTERFACES = (
    "IND2Overlapped", "IND2Adapter", "IND2CompletionQueue", "IND2QueuePair",
    "IND2MemoryRegion", "IND2Listener", "IND2Connector",
)

# Names shared by WinSock, NetworkDirect and the corresponding Rust declarations.
FIELDS = {
    "GUID": "Data1 Data2 Data3 Data4",
    "ND2_ADAPTER_INFO": """InfoVersion VendorId DeviceId AdapterId MaxRegistrationSize
        MaxWindowSize MaxInitiatorSge MaxReceiveSge MaxReadSge MaxTransferLength
        MaxInlineDataSize MaxInboundReadLimit MaxOutboundReadLimit MaxReceiveQueueDepth
        MaxInitiatorQueueDepth MaxSharedReceiveQueueDepth MaxCompletionQueueDepth
        InlineRequestThreshold LargeRequestThreshold MaxCallerData MaxCalleeData AdapterFlags""",
    "ND2_SGE": "Buffer BufferLength MemoryRegionToken",
    "ND2_RESULT": "Status BytesTransferred QueuePairContext RequestContext RequestType",
    "ND2_REQUEST_TYPE": "",
    "SOCKADDR": "sa_family sa_data",
    "IN_ADDR": "",
    "IN6_ADDR": "",
    "SOCKADDR_IN": "sin_family sin_port sin_addr sin_zero",
    "SOCKADDR_IN6": "sin6_family sin6_port sin6_flowinfo sin6_addr sin6_scope_id",
    "SOCKET_ADDRESS": "lpSockaddr iSockaddrLength",
    "SOCKET_ADDRESS_LIST": "iAddressCount Address",
    "OVERLAPPED": "Internal InternalHigh hEvent",
    "WSADATA": "wVersion wHighVersion iMaxSockets iMaxUdpDg lpVendorInfo szDescription szSystemStatus",
}


def compare(sdk, directory):
    includes = sdk / "include"
    header = (includes / "ndspi.h").read_text(encoding="utf-8-sig")
    fields = {kind: members.split() for kind, members in FIELDS.items()}
    for name in INTERFACES:
        body = re.search(r"DECLARE_INTERFACE_\(" + name + r",\s*\w+\)\s*\{(.*?)\};", header, re.S)
        methods = re.findall(r"(?:IFACEMETHOD|STDMETHOD)(?:_\(\w+,\s*(\w+)\)|\((\w+)\))", body[1])
        fields[name + "Vtbl"] = [first or second for first, second in methods]
    c = ["#define INITGUID", "#include <ws2tcpip.h>", "#include <ndsupport.h>", "#include <stdio.h>", "#include <stddef.h>", "int main(void) {"]
    rust = [f"#[path={json.dumps(str(FFI))}] mod ffi;", "use ffi::*;", "fn main() {"]
    for name, members in fields.items():
        c.append(f'printf("{name} %zu %zu\\n", sizeof({name}), (size_t)__alignof({name}));')
        rust.append(f'println!("{name} {{}} {{}}",size_of::<{name}>(),align_of::<{name}>());')
        for member in members:
            c.append(f'printf("{name}.{member} %zu\\n",offsetof({name},{member}));')
            rust.append(f'println!("{name}.{member} {{}}",std::mem::offset_of!({name},{member}));')
    for interface in INTERFACES:
        name = "IID_" + interface
        c.append(f'printf("{name} "); for(int i=0;i<16;i++) printf("%02x",((const unsigned char*)&{name})[i]); puts("");')
        rust.append(f'print!("{name} "); for b in unsafe {{ std::mem::transmute::<GUID,[u8;16]>({name}) }} {{print!("{{b:02x}}");}} println!();')
    for name in re.findall(r"^pub const (ND_\w+):", FFI.read_text(), re.M):
        c.append(f'printf("{name} %08x\\n",(unsigned){name});')
        rust.append(f'println!("{name} {{:08x}}",{name} as u32);')
    c.append("return 0;}")
    rust.append("}")
    (directory / "reference.c").write_text("\n".join(c))
    (directory / "binding.rs").write_text("\n".join(rust))
    subprocess.run(["cl", "/nologo", "/W4", "/WX", "/std:c11", f"/I{includes}", "reference.c"], cwd=directory, check=True)
    subprocess.run(["rustc", "--edition=2021", "binding.rs", "-o", "binding.exe"], cwd=directory, check=True)
    def output(name):
        return subprocess.check_output([str(directory / name)], text=True).splitlines()
    expected, actual = output("reference.exe"), output("binding.exe")
    if expected != actual:
        raise SystemExit("\n".join(difflib.unified_diff(expected, actual, fromfile="SDK", tofile="Rust", lineterm="")))
    print(f"PASS {len(actual)} ABI comparisons against {sdk}")

def compare_inventory(oracle, report):
    expected = []
    for line in oracle.splitlines():
        if " " not in line:
            expected.append({"address": line, "sdk": {}})
        else:
            field, value = line.split(" ", 1)
            expected[-1]["sdk"][field] = value if field == "AdapterId" else int(value)
    actual = [{key: row[key] for key in ("address", "sdk")} for row in report["addresses"]]
    order = lambda row: (row["address"], row["sdk"]["AdapterId"])
    if sorted(expected, key=order) != sorted(actual, key=order):
        raise ValueError(f"SDK inventory differs from Rust\nSDK: {expected!r}\nRust: {actual!r}")
    status = "complete" if expected else "empty"
    if report["status"] != status or report["errors"]:
        raise ValueError(f"Unexpected probe status: {report!r}")
    print(f"PASS {len(actual)} live NDv2 addresses and {sum(len(row['sdk']) for row in actual)} adapter fields")

def check_live(sdk, directory, program):
    source = Path(__file__).with_name("sdk_inventory.c").resolve()
    subprocess.run(["cl", "/nologo", "/W4", "/WX", "/O2", "/MT", "/std:c11",
                    f"/I{sdk / 'include'}", str(source), "/Fesdk-inventory.exe", "/link",
                    f"/LIBPATH:{sdk / 'lib/x64'}", "ndutil.lib", "ws2_32.lib", "advapi32.lib"],
                   cwd=directory, check=True)
    oracle = subprocess.check_output([str(directory / "sdk-inventory.exe")], text=True, timeout=30)
    report = subprocess.check_output([str(program), "probe", "--json"], text=True, timeout=30)
    compare_inventory(oracle, json.loads(report))

def check_f5(sdk, directory, library):
    cq = Path(__file__).resolve().parents[2] / "src/rdma_cq_selftest.cpp"
    rust_libs = [str(library), "bcrypt.lib", "advapi32.lib", "ws2_32.lib", "ntdll.lib",
                 "userenv.lib", "synchronization.lib"]
    for name, defines, libraries in [("cpp", [], []), ("rust", ["/DF5_RUST_FILE_BACKEND"], rust_libs)]:
        exe = f"cq-{name}.exe"
        subprocess.run(["cl", "/nologo", "/W4", "/WX", "/O2", "/MT", "/std:c++17", "/EHsc",
                        *defines, f"/I{sdk / 'include'}", str(cq), f"/Fe{exe}", "/link",
                        f"/LIBPATH:{sdk / 'lib/x64'}", "ndutil.lib", "ws2_32.lib", *libraries],
                       cwd=directory, check=True)
        subprocess.run([str(directory / exe)], cwd=directory, timeout=30, check=True)
    source = Path(__file__).with_name("f5_registration.c").resolve()
    subprocess.run(["cl", "/nologo", "/W4", "/WX", "/O2", "/MT", "/std:c11",
                    f"/I{sdk / 'include'}", str(source), "/Fef5-registration.exe", "/link",
                    *rust_libs], cwd=directory, check=True)
    log = subprocess.check_output([str(directory / "f5-registration.exe")], text=True, timeout=30)
    for diagnostic, count in [("MaxInboundReadLimit=3  MaxOutboundReadLimit=8", 2),
                              ("flags=0xA9", 2), ("MaxWindowSize (4096) < test window (4097)", 1),
                              ("WARNING:", 1), ("adapter Query failed", 1)]:
        if log.count(diagnostic) != count:
            raise ValueError(f"Unexpected STag diagnostic {diagnostic!r}\n{log}")
    print(log, end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe", type=Path, help="Also compare the local inventory of this Rust CLI against the SDK")
    parser.add_argument("--f5-lib", type=Path, help="Check F5 Rust completion buffering and registration")
    options = parser.parse_args()
    sdk = Path(os.environ["NETWORKDIRECT_SDK"]).resolve(strict=True)
    with TemporaryDirectory() as temporary:
        directory = Path(temporary)
        compare(sdk, directory)
        if options.probe:
            check_live(sdk, directory, options.probe.resolve(strict=True))
        if options.f5_lib:
            check_f5(sdk, directory, options.f5_lib.resolve(strict=True))
