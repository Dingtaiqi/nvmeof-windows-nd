// SPDX-FileCopyrightText: 2026 Dingtaiqi
// SPDX-License-Identifier: Apache-2.0
// Test-only endpoint, included by the StorPort miniport in a separate build.
// One PASSIVE-level worker owns the queues after attach. The paged namespace
// survives a controller reconnect for the lifetime of the test driver image.
#define RDSIM_BLOCKS (48u * 1024u * 1024u / 512u)
#define RDSIM_PAGE_BYTES 4096u
#define RDSIM_PAGES (RDSIM_BLOCKS * 512u / RDSIM_PAGE_BYTES)
C_ASSERT(RDSIM_PAGES <= MAXUSHORT);
C_ASSERT(RDSIM_BLOCKS * 512u % RDSIM_PAGE_BYTES == 0);
#define RDSIM_SERIAL "NVMEOFRDSIM00000001"

typedef struct {
    USHORT Qid;
    USHORT NextCid;
    ULONG Key;
    BOOLEAN Open;
} RDSIM_QUEUE;

// Both images are RAM. Stable models controller media across a simulated
// power loss; DirtyPages lists each changed page once between barriers.
typedef struct {
    UCHAR Visible[RDSIM_BLOCKS * 512u];
    UCHAR Stable[RDSIM_BLOCKS * 512u];
    ULONG DirtyBits[(RDSIM_PAGES + 31u) / 32u];
    USHORT DirtyPages[RDSIM_PAGES];
    ULONG DirtyCount;
} RDSIM_MEDIA;

static struct {
    RDSIM_MEDIA* Media;
    RDSIM_QUEUE Admin, Io;
    USHORT Controller;
    ULONG Flushes, Losses, PowerLosses, ErrorLbaPlusOne, FailedCompletions;
    ULONGLONG NextPoll;
    BOOLEAN Offline, PowerOff;
} g_sim;

static VOID RdSimMarkDirty(ULONG offset, ULONG len)
{
    RDSIM_MEDIA* media = g_sim.Media;
    ULONG last = (offset + len - 1u) / RDSIM_PAGE_BYTES;
    for (ULONG page = offset / RDSIM_PAGE_BYTES; page <= last; ++page) {
        ULONG mask = 1u << (page % 32u);
        ULONG* word = &media->DirtyBits[page / 32u];
        if ((*word & mask) == 0) {
            *word |= mask;
            media->DirtyPages[media->DirtyCount++] = (USHORT)page;
        }
    }
}

// All calls run on the same worker as I/O. Flush publishes dirty pages;
// power loss restores those pages from the last committed image.
static VOID RdSimDrainCache(BOOLEAN commit)
{
    RDSIM_MEDIA* media = g_sim.Media;
    for (ULONG i = 0; i < media->DirtyCount; ++i) {
        ULONG page = media->DirtyPages[i];
        ULONG off = page * RDSIM_PAGE_BYTES;
        if (commit) RtlCopyMemory(media->Stable + off, media->Visible + off, RDSIM_PAGE_BYTES);
        else RtlCopyMemory(media->Visible + off, media->Stable + off, RDSIM_PAGE_BYTES);
        media->DirtyBits[page / 32u] &= ~(1u << (page % 32u));
    }
    media->DirtyCount = 0;
}

static BOOLEAN RdSimOnline(VOID)
{
    ULONGLONG now = KeQueryInterruptTime();
    if (now >= g_sim.NextPoll) {
        ULONG down = 0, powerOff = 0, errorLba = 0, fallback = 0;
        RTL_QUERY_REGISTRY_TABLE values[4] = {0};
        values[0].Flags = RTL_QUERY_REGISTRY_DIRECT | RTL_QUERY_REGISTRY_TYPECHECK;
        values[0].Name = L"LinkDown";
        values[0].EntryContext = &down;
        values[0].DefaultType = REG_DWORD | (REG_DWORD << RTL_QUERY_REGISTRY_TYPECHECK_SHIFT);
        values[0].DefaultData = &fallback;
        values[0].DefaultLength = sizeof(fallback);
        values[1] = values[0];
        values[1].Name = L"PowerLoss";
        values[1].EntryContext = &powerOff;
        values[2] = values[0];
        values[2].Name = L"ErrorLbaPlusOne";
        values[2].EntryContext = &errorLba;
        NTSTATUS st = RtlQueryRegistryValues(RTL_REGISTRY_ABSOLUTE, NVMEOFND_REG_KEY, values, NULL, NULL);
        BOOLEAN offline = !NT_SUCCESS(st) || down != 0 || powerOff != 0;
        if (NT_SUCCESS(st)) {
            if (powerOff && !g_sim.PowerOff && g_sim.Media) {
                NvmeofndTrace(L"SimRestoredPages", g_sim.Media->DirtyCount);
                RdSimDrainCache(FALSE);
                NvmeofndTrace(L"SimPowerLosses", ++g_sim.PowerLosses);
            }
            g_sim.PowerOff = powerOff != 0;
            g_sim.ErrorLbaPlusOne = errorLba;
        }
        if (offline && !g_sim.Offline) NvmeofndTrace(L"SimLinkLosses", ++g_sim.Losses);
        g_sim.Offline = offline;
        g_sim.NextPoll = now + 100 * 10000ULL;
    }
    return !g_sim.Offline;
}

static NTSTATUS RdSimOpen(USHORT qid, USHORT* controller, PVOID* out)
{
    RDSIM_QUEUE* queue = qid ? &g_sim.Io : &g_sim.Admin;
    *out = NULL;
    if (!RdSimOnline()) return STATUS_DEVICE_NOT_CONNECTED;
    if (qid > 1 || queue->Open) return STATUS_INVALID_DEVICE_STATE;
    if (!qid) {
        if (g_sim.Media == NULL) {
            g_sim.Media = ExAllocatePool2(POOL_FLAG_PAGED, sizeof(RDSIM_MEDIA), NVMEOFND_TAG);
            if (!g_sim.Media) return STATUS_INSUFFICIENT_RESOURCES;
            // The service key persists across boots; counters describe this RAM namespace.
            NvmeofndTrace(L"SimLinkLosses", 0);
            NvmeofndTrace(L"SimFlushes", 0);
            NvmeofndTrace(L"SimPowerLosses", 0);
            NvmeofndTrace(L"SimRestoredPages", 0);
            NvmeofndTrace(L"SimFailedRwCompletions", 0);
            NvmeofndTrace(L"TraceControllerReopens", 0);
            NvmeofndTrace(L"TraceControllerReopenStatus", STATUS_SUCCESS);
        }
        if (++g_sim.Controller == 0 || g_sim.Controller == 0xffff) g_sim.Controller = 1;
        *controller = g_sim.Controller;
    } else if (!g_sim.Admin.Open || *controller != g_sim.Controller) {
        return STATUS_INVALID_DEVICE_STATE;
    }
    queue->Open = TRUE;
    queue->Qid = qid;
    queue->NextCid = 0;
    queue->Key = 0x6e000000u | ((ULONG)g_sim.Controller << 1) | qid;
    *out = queue;
    return STATUS_SUCCESS;
}

static VOID RdSimClose(PVOID conn)
{
    if (conn) ((RDSIM_QUEUE*)conn)->Open = FALSE;
}

static UCHAR RdSimDescribe(UCHAR cns, ULONG nsid, PUCHAR data)
{
    static const UCHAR uuid[16] = {0x52,0x44,0x53,0x49,0x4d,0x01,0x4a,0x75,
                                   0x85,0xf1,0x10,0x8a,0x97,0x13,0x34,0xf2};
    RtlZeroMemory(data, NVMEOF_IDENTIFY_SIZE);
    if (cns == NVMEOF_ID_CNS_CTRL && nsid == 0) {
        RtlCopyMemory(data + NVMEOF_ID_CTRL_OFF_SN, RDSIM_SERIAL, sizeof(RDSIM_SERIAL)-1);
        RtlCopyMemory(data + NVMEOF_ID_CTRL_OFF_MN, "StorPort RDMA simulation", 24);
        data[NVMEOF_ID_CTRL_OFF_VWC] = NVMEOF_CTRL_VWC_PRESENT;
        nvmeof_wr16(data + NVMEOF_ID_CTRL_OFF_CNTLID, g_sim.Controller);
        nvmeof_wr32(data + NVMEOF_ID_CTRL_OFF_IOCCSZ, 4);
        nvmeof_wr32(data + NVMEOF_ID_CTRL_OFF_SGLS, NVMEOF_CTRL_SGLS_KEYED);
    } else if (cns == NVMEOF_ID_CNS_NS && nsid == 1) {
        nvmeof_wr64(data + NVMEOF_ID_NS_OFF_NSZE, RDSIM_BLOCKS);
        nvmeof_wr64(data + NVMEOF_ID_NS_OFF_NCAP, RDSIM_BLOCKS);
        nvmeof_wr64(data + NVMEOF_ID_NS_OFF_NUSE, RDSIM_BLOCKS);
        data[NVMEOF_ID_NS_OFF_LBAF + 2] = 9;
    } else if (cns == NVMEOF_ID_CNS_NS_DESC_LIST && nsid == 1) {
        data[0] = NVMEOF_NIDT_UUID;
        data[1] = sizeof(uuid);
        RtlCopyMemory(data + 4, uuid, sizeof(uuid));
    } else return NVMEOF_SC_INVALID_FIELD;
    return 0;
}

// The SGL identifies the one buffer mapped for this command. Access only the
// worker's original mapping after checking its length, address and queue key.
static UCHAR RdSimTarget(RDSIM_QUEUE* queue, const nvmeof_sqe* sqe, PUCHAR mapped, ULONG len)
{
    const UCHAR* desc = sqe->dptr.raw;
    if (sqe->flags != NVMEOF_CMD_FLAGS_METABUF || desc[15] != NVMEOF_SGL_TS_KEYED_NORMAL ||
        nvmeof_rd24(desc + 8) != len || nvmeof_rd64(desc) != (ULONG_PTR)mapped ||
        nvmeof_rd32(desc + 11) != (len ? queue->Key : 0)) return NVMEOF_SC_SGL_INVALID_DATA;
    if (queue->Qid == 0) {
        if (sqe->opcode != NVMEOF_OPC_IDENTIFY || len != NVMEOF_IDENTIFY_SIZE) return NVMEOF_SC_INVALID_FIELD;
        return RdSimDescribe((UCHAR)sqe->cdw10, sqe->nsid, mapped);
    }
    if (sqe->nsid != 1) return NVMEOF_SC_INVALID_NS;
    if (sqe->opcode == NVMEOF_OPC_FLUSH) {
        if (len) return NVMEOF_SC_INVALID_FIELD;
        RdSimDrainCache(TRUE);
        NvmeofndTrace(L"SimFlushes", ++g_sim.Flushes);
        return 0;
    }
    if (sqe->opcode != NVMEOF_OPC_READ && sqe->opcode != NVMEOF_OPC_WRITE) return NVMEOF_SC_INVALID_OPCODE;
    ULONG lba = sqe->cdw10, blocks = (sqe->cdw12 & 0xffff) + 1;
    if (sqe->cdw11 || lba >= RDSIM_BLOCKS || blocks > RDSIM_BLOCKS - lba) return NVMEOF_SC_LBA_RANGE;
    if (!mapped || len != blocks * 512u) return NVMEOF_SC_SGL_INVALID_DATA;
    // A media error leaves the controller connected and this command untouched.
    if (g_sim.ErrorLbaPlusOne > lba && g_sim.ErrorLbaPlusOne - lba <= blocks) return NVMEOF_SC_DATA_XFER_ERROR;
    ULONG offset = lba * 512u;
    PUCHAR visible = g_sim.Media->Visible + offset;
    if (sqe->opcode == NVMEOF_OPC_READ) {
        if (sqe->cdw12 & NVMEOFND_RW_FUA) {
            RtlCopyMemory(g_sim.Media->Stable + offset, visible, len);
            RtlCopyMemory(mapped, g_sim.Media->Stable + offset, len);
        } else {
            RtlCopyMemory(mapped, visible, len);
        }
    } else {
        RtlCopyMemory(visible, mapped, len);
        // FUA commits exactly the command's sectors, including an overwrite
        // within a dirty page. Its neighbours can still be lost.
        if (sqe->cdw12 & NVMEOFND_RW_FUA) RtlCopyMemory(g_sim.Media->Stable + offset, mapped, len);
        else RdSimMarkDirty(offset, len);
    }
    return 0;
}

static NTSTATUS RdSimSubmit(RDSIM_QUEUE* queue, NVTCPK_CMD* cmd)
{
    nvmeof_sqe sqe = {0};
    nvmeof_cqe cqe = {0};
    BOOLEAN write = cmd->opcode == NVMEOF_OPC_WRITE;
    PUCHAR mapped = write ? cmd->inData : cmd->outData;
    ULONG len = write ? cmd->inBytes : cmd->outBytes;
    cmd->done = FALSE;
    cmd->dataLen = 0;
    cmd->status = 0xff;
    if (!queue || !queue->Open || !RdSimOnline()) return NVMEOF_TCPK_CONTROLLER_LOST;
    if ((write && cmd->outBytes) || (!write && cmd->inBytes) ||
        (len && !mapped) || len > NVMEOFND_CHUNK_MAX) return STATUS_INVALID_PARAMETER;
    sqe.opcode = cmd->opcode;
    sqe.flags = NVMEOF_CMD_FLAGS_METABUF;
    sqe.command_id = ++queue->NextCid;
    sqe.nsid = cmd->nsid;
    sqe.cdw10 = (UINT32)cmd->cdw10_11;
    sqe.cdw11 = (UINT32)(cmd->cdw10_11 >> 32);
    sqe.cdw12 = cmd->cdw12;
    if (len) nvmeof_sgl_set_keyed(&sqe.dptr, (ULONG_PTR)mapped, len, queue->Key);
    else nvmeof_sgl_set_null(&sqe.dptr);
    // Synchronous queue model: exactly one completion per submitted capsule.
    cqe.command_id = sqe.command_id;
    cqe.sq_id = queue->Qid;
    UCHAR sc = RdSimTarget(queue, &sqe, mapped, len);
    cqe.status = NVMEOF_STATUS_CQE(0, sc);
    cmd->cid = cqe.command_id;
    cmd->status = nvmeof_status_sc(cqe.status);
    cmd->dataLen = cmd->status ? 0 : cmd->outBytes;
    cmd->done = TRUE;
    return STATUS_SUCCESS;
}

static NTSTATUS RdSimBatch(PVOID conn, NVTCPK_CMD* cmds, ULONG count)
{
    for (ULONG i = 0; i < count; ++i) {
        NTSTATUS st = RdSimSubmit(conn, &cmds[i]);
        if (!NT_SUCCESS(st)) return st;
    }
    return STATUS_SUCCESS;
}

static NTSTATUS RdSimCommand(PVOID conn, UCHAR op, ULONG nsid, ULONGLONG cdw10_11, ULONG cdw12,
                             PVOID input, ULONG inBytes, PVOID output, ULONG outBytes, UCHAR* status)
{
    NVTCPK_CMD cmd = {0};
    cmd.opcode = op;
    cmd.nsid = nsid;
    cmd.cdw10_11 = cdw10_11;
    cmd.cdw12 = cdw12;
    cmd.inData = input;
    cmd.inBytes = inBytes;
    cmd.outData = output;
    cmd.outBytes = outBytes;
    NTSTATUS st = RdSimSubmit(conn, &cmd);
    *status = cmd.status;
    return st;
}

static NTSTATUS RdSimIdentify(PVOID conn, UCHAR cns, ULONG nsid, PVOID data)
{
    UCHAR sc;
    NTSTATUS st = RdSimCommand(conn, NVMEOF_OPC_IDENTIFY, nsid, cns, 0, NULL, 0, data, NVMEOF_IDENTIFY_SIZE, &sc);
    return NT_SUCCESS(st) && sc ? STATUS_IO_DEVICE_ERROR : st;
}
