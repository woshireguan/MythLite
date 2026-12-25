const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const LOG = path.join(ROOT, 'logs', 'screenhost.log');
const LOG_MAX = 8 * 1024 * 1024;
const W = 480, H = 480;
const FRAME = W * H * 4;

function log(msg) {
  const line = new Date().toISOString() + ' ' + msg;
  try {
    if (fs.existsSync(LOG) && fs.statSync(LOG).size > LOG_MAX) {
      try { fs.unlinkSync(LOG + '.1'); } catch (e) { }
      try { fs.renameSync(LOG, LOG + '.1'); } catch (e) { }
    }
    fs.appendFileSync(LOG, line + '\n');
  } catch (e) { }
  console.log(line);
}

const SN = 'MCVKA120480*0480S*********';
const M = (vic, pol, ht, vt, ha, va, pix, vf, ho, vo, hsw, vsw) => ({
  sn_code: SN, vic, polarity: pol, htotal: ht, vtotal: vt, hactive: ha, vactive: va,
  pixclk: pix, vfreq: vf, hoffset: ho, voffset: vo, hsyncwidth: hsw, vsyncwidth: vsw
});
const MODES = [
  M(143, 7, 600, 490, 480, 480, 1764, 6000, 100, 8, 50, 4),
  M(147, 7, 452, 568, 240, 320, 1540, 6000, 190, 260, 5, 20),
  M(148, 7, 568, 452, 320, 240, 1540, 6000, 206, 190, 20, 5),
  M(156, 7, 640, 352, 240, 240, 1350, 6000, 190, 51, 10, 10),
  M(160, 7, 544, 996, 360, 960, 3263, 6000, 102, 33, 40, 10),
  M(159, 7, 600, 375, 480, 272, 1350, 6000, 100, 90, 50, 5)
];

let addon;
try {
  addon = require(path.join(ROOT, 'addon', 'MSDisplayAddon.node'));
} catch (e) {
  log('require addon failed: ' + e.message);
  process.exit(1);
}

let attached = false;
let handle = 0;
let latest = null;
let acc = Buffer.alloc(0);
let pushed = 0;
let sent = 0;
let pushBytes = 0;
let frames = 0;
let initDone = false;
let initOk = false;
let svpValue = null;
let svpTries = 0;
let attachSeq = 0;
let attachCount = 0;
let lastPushedFrame = -1;
let scanTimer = null;

process.stdin.on('data', (chunk) => {
  acc = acc.length ? Buffer.concat([acc, chunk]) : chunk;
  while (acc.length >= FRAME) {
    latest = acc.slice(0, FRAME);
    acc = acc.slice(FRAME);
    frames++;
  }
});
process.stdin.on('end', () => {
  log('stdin ended');
  try { addon.DisplayStop(); } catch (e) { }
  try { addon.Stop(); } catch (e) { }
  process.exit(0);
});

function trySetVideoParam(seq) {
  if (seq !== attachSeq || !attached) return;
  try {
    const p = addon.DisplaySetVideoParam(handle);
    if (p && p.then) {
      p.then(v => {
        svpValue = v;
        if (v === 0) {
          initOk = true;
          initDone = true;
          log('SetVideoParam resolved ' + v);
        } else {
          initDone = true;
          log('SetVideoParam resolved ' + v + ' (not 0), retrying');
          scheduleSvpRetry(seq);
        }
      }).catch(e => {
        initDone = true;
        log('SetVideoParam reject ' + e.message);
        scheduleSvpRetry(seq);
      });
    } else {
      svpValue = p;
      if (p === 0) {
        initOk = true;
        initDone = true;
        log('SetVideoParam sync ' + p);
      } else {
        initDone = true;
        log('SetVideoParam sync ' + p + ' (not 0), retrying');
        scheduleSvpRetry(seq);
      }
    }
  } catch (e) {
    initDone = true;
    log('SetVideoParam err ' + e.message);
    scheduleSvpRetry(seq);
  }
}

// 重试不设上限。若在这里收手（曾经满 5 次就放弃），面板会永久黑屏，
// 而主管进程的四条重启条件都不会触发：心跳照常输出、进程活着、
// stdout 也有内容。2026-11-21 审计必改项。
function scheduleSvpRetry(seq) {
  svpTries++;
  log('SetVideoParam retry ' + svpTries + ' in 10s');
  setTimeout(() => { trySetVideoParam(seq); }, 10000);
}

// 设备刚重新枚举后立刻做同步 USB 读会卡住整个事件循环（2026-11-21 实测）。
// 初始化拆成带间隔的三步，每步单独 try，失败只记录不抛出；SN 只在进程首次 attach 时读，
// 重新枚举后的 attach 不再重复这次同步读。
function bringUp(seq) {
  if (seq !== attachSeq || !attached) return;
  if (attachCount === 1) {
    setTimeout(() => {
      if (seq !== attachSeq || !attached) return;
      try { log('SN ' + addon.DisplayReadFlash(handle)); } catch (e) { log('ReadFlash err ' + e.message); }
    }, 3000);
  }
  setTimeout(() => {
    if (seq !== attachSeq || !attached) return;
    try { log('AddVideoParam ' + addon.DisplayAddVideoParam(handle, W, H, 60)); } catch (e) { log('AddVideoParam err ' + e.message); }
  }, 4000);
  setTimeout(() => {
    if (seq !== attachSeq || !attached) return;
    trySetVideoParam(seq);
  }, 5000);
}

function onAttach(info) {
  attachSeq++;
  attachCount++;
  initDone = false;
  initOk = false;
  svpValue = null;
  svpTries = 0;
  const seq = attachSeq;
  log('ATTACH ' + info.handle + ' ' + JSON.stringify(info.resolution) + ' vid=' + info.vid + ' pid=' + info.pid);
  bringUp(seq);
}

addon.Start((info) => {
  log('EVENT ' + JSON.stringify(info));
  if (info && info.type === 0 && info.handle && !attached) {
    attached = true;
    handle = info.handle;
    onAttach(info);
  } else if (info && info.type === 1) {
    attached = false;
    handle = 0;
    initDone = false;
    initOk = false;
    log('detached');
  }
});

function startScan() {
  try { log('DisplayStart ' + addon.DisplayStart(MODES)); } catch (e) { log('DisplayStart err ' + e.message); }
}

startScan();
setTimeout(startScan, 1500);
if (scanTimer) clearInterval(scanTimer);
scanTimer = setInterval(() => { if (!attached) startScan(); }, 3000);

// 只在拿到新帧时送一次，厂商 addon 内部缓冲随之更新。
setInterval(() => {
  if (!attached || !handle || !latest || !initOk) return;
  if (frames === lastPushedFrame) return;
  lastPushedFrame = frames;
  try {
    addon.PushData(latest, W, H, handle);
    pushed++;
    pushBytes += FRAME;
    log('pushed ' + pushed + ' frames=' + frames + ' bytes=' + pushBytes);
  } catch (e) {
    log('PushData err ' + e.message);
  }
}, 100);

// 面板要连续流才能刷新。这里是 DisplaySendPicture 的调用节奏：33 毫秒定时器，
// 单次同步发送约 46 毫秒，实测调用频率约 21 次/秒；addon 自己按 60 帧/秒的节奏
// 往 USB 写帧，实测线上 57 帧/秒（15 秒 858 次写，每次 460816 字节）。
setInterval(() => {
  if (!attached || !handle || !initOk) return;
  try {
    addon.DisplaySendPicture(W, H, handle);
    sent++;
    if (sent === 1) log('first picture sent, handle=' + handle);
    if (sent % 300 === 0) log('sent ' + sent);
  } catch (e) {
    log('SendPicture err ' + e.message);
  }
}, 33);

setInterval(() => {
  if (!attached || !handle) return;
  try {
    log('device ack SN=' + addon.DisplayReadFlash(handle));
  } catch (e) {
    log('device ack err ' + e.message);
  }
}, 30000);

// 心跳：主管进程据此判断本进程是否卡死（静默超过 60 秒即被重启）。
// 周期 15 秒，与阈值有 4 倍余量。
setInterval(() => {
  log('alive attached=' + attached + ' handle=' + handle +
      ' initDone=' + initDone + ' initOk=' + initOk + ' svp=' + svpValue +
      ' pushed=' + pushed + ' pushBytes=' + pushBytes + ' sent=' + sent + ' frames=' + frames);
}, 15000);

log('screenhost started, addon log dir=' + path.join(process.env.LOCALAPPDATA || '', 'MythCool', 'OtherLogs'));
