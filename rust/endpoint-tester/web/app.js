const form = document.querySelector('#chat');
const headers = document.querySelector('#headers');
const status = document.querySelector('#status');
const result = document.querySelector('#result');
const reasoning = document.querySelector('#reasoning');
const usage = document.querySelector('#usage');
const submit = form.querySelector('[type=submit]');
const rateLimit = document.querySelector('#rate-limit');
const base = form.elements.namedItem('base_url');

const operation = document.querySelector('#operation');
const provider = document.querySelector('#provider');
const providerStatus = document.querySelector('#provider-status');
const presets = {
  'Custom URL': '',
  'Custom Local Gateway': 'http://127.0.0.1:20128/v1',
  'OpenAI (Official)': 'https://api.openai.com/v1',
  'OpenRouter': 'https://openrouter.ai/api/v1',
  'Nvidia NIM': 'https://integrate.api.nvidia.com/v1',
  'Google AI Studio (Gemini)': 'https://generativelanguage.googleapis.com/v1beta/openai',
  'Cloudflare Workers AI': 'https://api.cloudflare.com/client/v4/accounts/YOUR_ACCOUNT_ID/ai/run'
};
const capability = { chat: 'chat', speech: 'tts', transcription: 'stt', image: 'image', video: 'video' };
const methodGroup = document.querySelector('#chat-method');
const methodSelect = form.elements.namedItem('method');

function updateChatMethods() {
  methodGroup.hidden = operation.value !== 'chat' || methodSelect.options.length < 2;
  methodSelect.disabled = methodGroup.hidden;
  rateLimit.hidden = operation.value !== "chat" || (!methodGroup.hidden && methodSelect.selectedIndex > 0);
}

let capabilityRequest;
let capabilitiesReady = true;
let requestPending = false;

function updateSubmit() {
  submit.disabled = !capabilitiesReady || requestPending || !operation.value;
  rateLimit.disabled = submit.disabled;
}

provider.addEventListener('change', async () => {
  if (capabilityRequest) capabilityRequest.abort();
  const controller = new AbortController();
  capabilityRequest = controller;
  const selected = provider.value;
  base.value = presets[selected];
  base.dispatchEvent(new Event('input'));
  capabilitiesReady = false;
  updateSubmit();
  providerStatus.textContent = 'Loading provider options…';
  try {
    const response = await fetch('/api/providers/' + encodeURIComponent(selected), { signal: controller.signal });
    if (!response.ok) throw new Error('Could not load provider options.');
    const data = await response.json();
    if (controller.signal.aborted) return;
    for (const option of operation.options) {
      const enabled = data.operations.includes(capability[option.value]);
      option.disabled = option.hidden = !enabled;
    }
    if (operation.selectedOptions[0]?.disabled || !operation.value) {
      operation.value = Array.from(operation.options).find(option => !option.disabled)?.value || '';
    }
    methodSelect.replaceChildren(...data.chat_methods
      .map(method => new Option(method, method)));
    operation.dispatchEvent(new Event('change'));
    providerStatus.textContent = '';
    capabilitiesReady = true;
  } catch (error) {
    if (!controller.signal.aborted) providerStatus.textContent = error.message;
  } finally {
    if (capabilityRequest === controller) updateSubmit();
  }
});

const audio = document.querySelector('#audio-result');
const download = document.querySelector('#result-download');
let downloadUrl;

const images = document.querySelector('#image-results');
const video = document.querySelector('#video-result');
const checkVideo = document.querySelector('#check-video');
let taskId;
let videoEndpoint;
let connectionVersion = 0;

function resetConnectionResults() {
  connectionVersion++;
  taskId = undefined;
  videoEndpoint = undefined;
  clearDownload();
  images.replaceChildren();
  video.replaceChildren();
  checkVideo.hidden = true;
  result.textContent = '';
  reasoning.hidden = true;
  reasoning.querySelector('pre').textContent = '';
  usage.textContent = '';
  status.textContent = '';
}

function renderVideo(data, endpoint) {
  video.textContent = data.status;
  if (data.url) {
    const url = new URL(data.url);
    if (url.protocol === 'https:' && !url.username && !url.password) {
      const link = document.createElement('a');
      link.href = url.href;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      link.textContent = 'Open video';
      video.append(' ', link);
    }
  }
  const pending = !data.url && ['Submitted', 'Pending'].includes(data.status);
  taskId = pending ? data.task_id : undefined;
  videoEndpoint = pending ? endpoint : undefined;
  checkVideo.hidden = !taskId || base.value !== endpoint || operation.value !== 'video';
}

function renderImages(items) {
  for (const [index, item] of items.entries()) {
    const row = document.createElement('figure');
    const link = document.createElement('a');
    if (item.b64_json && ['png', 'jpeg', 'webp'].includes(item.format)) {
      const source = 'data:image/' + item.format + ';base64,' + item.b64_json;
      const preview = document.createElement('img');
      preview.src = source;
      preview.alt = 'Generated image ' + (index + 1);
      row.append(preview);
      link.href = source;
      link.download = 'image-' + (index + 1) + '.' + item.format;
      link.textContent = 'Download image';
    } else {
      const url = new URL(item.url);
      if (url.protocol !== 'https:' || url.username || url.password) continue;
      link.href = url.href;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      link.textContent = 'Open image ' + (index + 1);
    }
    row.append(link);
    images.append(row);
  }
}

function clearDownload() {
  audio.removeAttribute('src');
  audio.load();
  audio.hidden = true;
  download.removeAttribute('href');
  download.hidden = true;
  if (downloadUrl) URL.revokeObjectURL(downloadUrl);
  downloadUrl = undefined;
}

operation.addEventListener('change', () => {
  updateChatMethods();
  const live = operation.value === 'chat' && methodSelect.value === 'Gemini Live';
  const sampling = operation.value === 'chat' && !live;
  const reasoning = sampling && (provider.value === 'Nvidia NIM' ||
    (provider.value === 'Google AI Studio (Gemini)' && methodSelect.selectedIndex === 0));
  checkVideo.hidden = !taskId || base.value !== videoEndpoint || operation.value !== 'video';
  for (const group of form.querySelectorAll('[data-mode]')) {
    const visible = ({ live, sampling, reasoning })[group.dataset.mode] ??
      group.dataset.mode.split(' ').includes(operation.value);
    group.hidden = !visible;
    group.querySelector('input, textarea, select, button').disabled = !visible;
  }
});

methodSelect.addEventListener('change', () => {
  resetConnectionResults();
  operation.dispatchEvent(new Event('change'));
});

function showDownload(blob, filename, label) {
  downloadUrl = URL.createObjectURL(blob);
  download.href = downloadUrl;
  download.download = filename;
  download.textContent = label;
  download.hidden = false;
}

function showAudio(blob, format) {
  showDownload(blob, 'speech.' + format, 'Download audio');
  if (format !== 'pcm') {
    audio.src = downloadUrl;
    audio.hidden = false;
  }
}

function encodeFile(file, limit) {
  if (!file || !file.size || file.size > limit * 1024 * 1024) {
    throw new Error('Select a nonempty file up to ' + limit + ' MiB.');
  }
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.addEventListener('load', () => resolve(reader.result.split(',', 2)[1]));
    reader.addEventListener('error', () => reject(new Error('Could not read the selected file.')));
    reader.readAsDataURL(file);
  });
}

document.querySelector('#add-header').addEventListener('click', () => {
  const row = document.createElement('div');
  row.className = 'header-row';
  const name = document.createElement('input');
  name.placeholder = 'Header name';
  name.setAttribute('aria-label', 'Header name');
  const value = document.createElement('input');
  value.type = 'password';
  value.autocomplete = 'off';
  value.placeholder = 'Header value';
  value.setAttribute('aria-label', 'Header value');
  const visibility = document.createElement('button');
  visibility.type = 'button';
  visibility.textContent = 'Show value';
  visibility.addEventListener('click', event => {
    event.stopPropagation();
    const reveal = value.type === 'password';
    value.type = reveal ? 'text' : 'password';
    visibility.textContent = reveal ? 'Hide value' : 'Show value';
  });
  const remove = document.createElement('button');
  remove.type = 'button';
  remove.textContent = 'Remove';
  remove.addEventListener('click', () => row.remove());
  row.append(name, value, visibility, remove);
  remove.addEventListener('click', resetConnectionResults);
  headers.append(row);
  name.focus();
});

base.addEventListener('input', () => {
  form.elements.namedItem('api_key').value = '';
  headers.replaceChildren();
  resetConnectionResults();
});
form.elements.namedItem('api_key').addEventListener('input', resetConnectionResults);
headers.addEventListener('input', resetConnectionResults);

async function stream(response, render) {
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let pending = '';
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) throw new Error('The response stream ended early.');
      pending += value;
      let boundary;
      while ((boundary = pending.indexOf('\n\n')) !== -1) {
        const frame = pending.slice(0, boundary);
        pending = pending.slice(boundary + 2);
        const lines = frame.split('\n');
        const type = lines.find(line => line.startsWith('event:'))?.slice(6).trim();
        const data = lines.find(line => line.startsWith('data:'));
        if (type === 'done') return;
        if (!data) continue;
        const parsed = JSON.parse(data.slice(5));
        if (type === 'upstream_error') throw new Error(parsed.error);
        render(parsed);
      }
    }
  } finally {
    await reader.cancel().catch(() => {});
  }
}

const modelList = document.querySelector('#models');
const modelsStatus = document.querySelector('#models-status');
const fetchModels = document.querySelector('#fetch-models');
const fetchVoices = document.querySelector('#fetch-voices');
const voiceList = document.querySelector('#voices');
const modelInput = form.elements.namedItem('model');
let catalogRequest;

function clearModels() {
  catalogRequest?.abort();
  modelList.replaceChildren();
  voiceList.replaceChildren();
  modelsStatus.textContent = '';
}

base.addEventListener('input', clearModels);
methodSelect.addEventListener('change', clearModels);
form.elements.namedItem('api_key').addEventListener('input', clearModels);
headers.addEventListener('input', clearModels);
headers.addEventListener('click', clearModels);
modelInput.addEventListener('input', () => {
  if (catalogRequest?.voices) catalogRequest.abort();
  voiceList.replaceChildren();
});

async function fetchCatalog(event) {
  const voices = event.currentTarget === fetchVoices;
  if (!base.reportValidity()) return;
  if (voices && !modelInput.reportValidity()) return;
  if (!voices) clearModels();
  else catalogRequest?.abort();
  const controller = new AbortController();
  controller.voices = voices;
  catalogRequest = controller;
  const key = voices ? 'voices' : 'models';
  modelsStatus.textContent = 'Fetching ' + key + '…';
  try {
    const { base_url, api_key, provider, method, model } = Object.fromEntries(new FormData(form));
    const response = await fetch(voices ? '/api/audio/voices' : '/api/models', {
      method: 'POST',
      signal: controller.signal,
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ base_url, api_key, provider, method, model, headers: requestHeaders() })
    });
    const data = await response.json().catch(() => ({}));
    if (!response.ok) throw new Error(data.error || 'Could not fetch ' + key + '.');
    if (controller.signal.aborted) return;
    (voices ? voiceList : modelList).replaceChildren(...data[key].map(id => {
      const option = new Option(id, id);
      if (voices && Object.hasOwn(data.voice_names ?? {}, id)) option.label = data.voice_names[id];
      return option;
    }));
    modelsStatus.textContent = data[key].length ? 'Fetched ' + data[key].length + ' ' + key + '.' : 'Endpoint returned no ' + key + '.';
  } catch (error) {
    if (!controller.signal.aborted) modelsStatus.textContent = error.message;
  }
}
fetchModels.addEventListener('click', fetchCatalog);
fetchVoices.addEventListener('click', fetchCatalog);

function requestHeaders() {
    const entries = Object.create(null);
    const names = new Set();
    for (const row of headers.children) {
      const [name, value] = row.querySelectorAll('input');
      const key = name.value.trim();
      if (!key && !value.value) continue;
      if (!key || names.has(key.toLowerCase())) throw new Error('Enter a unique name for each header.');
      names.add(key.toLowerCase());
      entries[key] = value.value;
    }
    return entries;
}

checkVideo.addEventListener('click', async () => {
  const endpoint = base.value;
  const version = connectionVersion;
  if (!taskId || videoEndpoint !== endpoint) return;
  checkVideo.disabled = requestPending = true;
  updateSubmit();
  status.textContent = 'Checking status…';
  try {
    const response = await fetch('/api/videos/status', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        base_url: endpoint, task_id: taskId, headers: requestHeaders(),
        api_key: form.elements.namedItem('api_key').value
      })
    });
    const data = await response.json().catch(() => ({}));
    if (version !== connectionVersion) return;
    if (!response.ok) throw new Error(data.error || 'Could not check task status.');
    renderVideo(data, endpoint);
    status.textContent = '';
  } catch (error) {
    if (version === connectionVersion) status.textContent = error.message;
  } finally {
    checkVideo.disabled = requestPending = false;
    updateSubmit();
  }
});

form.addEventListener('submit', async event => {
  event.preventDefault();
  if (!capabilitiesReady || requestPending || !operation.value) return;
  requestPending = true;
  updateSubmit();
  clearDownload();
  images.replaceChildren();
  video.replaceChildren();
  taskId = undefined;
  checkVideo.hidden = true;
  result.textContent = '';
  reasoning.hidden = true;
  reasoning.querySelector('pre').textContent = '';
  usage.textContent = '';
  status.textContent = 'Sending request…';
  const startedAt = performance.now();
  const version = connectionVersion;
  const mode = event.submitter === rateLimit ? 'rateLimit' : operation.value;
  const model = modelInput.value.trim();
  const counts = {};
  let streamWarning = '';
  const render = data => {
    if (version !== connectionVersion) return;
    if (data.warning) {
      streamWarning = data.warning;
      status.textContent = streamWarning;
      return;
    }
    result.textContent += data.content || '';
    if (data.reasoning) {
      reasoning.querySelector('pre').textContent += data.reasoning;
      reasoning.hidden = false;
    }
    for (const field of ['input', 'output', 'total']) {
      if (data.usage?.[field] != null) counts[field] = data.usage[field];
    }
  };
  const renderLive = data => {
    if (version !== connectionVersion) return;
    if (data.stage) {
      status.textContent = data.stage;
      return;
    }
    render(data);
    if (data.transcript) result.textContent += (data.content ? '\n\n' : '') + data.transcript;
    if (data.audio_wav) {
      const bytes = Uint8Array.from(atob(data.audio_wav), ch => ch.charCodeAt(0));
      showAudio(new Blob([bytes], { type: 'audio/wav' }), 'wav');
    }
    if (data.error) throw new Error(data.error);
  };
  try {
    const input = Object.fromEntries(new FormData(form));
    input.headers = requestHeaders();
    const live = mode === 'chat' && input.method === 'Gemini Live';
    const route = { chat: '/api/chat/completions', rateLimit: '/api/chat/rate-limits', speech: '/api/audio/speech', transcription: '/api/audio/transcriptions', image: '/api/images/generations', video: '/api/videos/generations' }[mode];
    if (mode === 'chat') {
      input.stream = form.elements.namedItem('stream').checked;
      if (live) input.voice = input.live_voice;
      for (const field of ['temperature', 'top_p', 'max_tokens', 'reasoning_budget']) {
        if (input[field]) input[field] = Number(input[field]);
        else delete input[field];
      }
    }
    if (mode === 'image') input.n = Number(input.n);
    if (mode === 'speech') input.speed = Number(input.speed);
    if (mode === 'transcription') {
      input.file = await encodeFile(input.audio, 25);
      input.filename = input.audio.name;
      delete input.audio;
    }
    if (mode === 'video') {
      input.duration = Number(input.duration);
      if (input.frame?.name) {
        input.image = { filename: input.frame.name, data: await encodeFile(input.frame, 10) };
      }
      delete input.frame;
    }
    if (version !== connectionVersion) return;
    const headers = { 'Content-Type': 'application/json' };
    if (live) headers.Accept = 'text/event-stream';
    const response = await fetch(route, {
      method: 'POST',
      headers,
      body: JSON.stringify(input)
    });
    if (version !== connectionVersion) return;
    if (response.ok && mode === 'speech') {
      const blob = await response.blob();
      if (version !== connectionVersion) return;
      showAudio(blob, input.response_format);
    } else if (response.ok && response.headers.get('content-type')?.startsWith('text/event-stream')) {
      await stream(response, live ? renderLive : render);
    } else {
      const data = await response.json().catch(() => ({}));
      if (version !== connectionVersion) return;
      const partialLive = live && Object.hasOwn(data, 'audio_wav');
      if (!response.ok && !partialLive) throw new Error(data.error || `Request failed (HTTP ${response.status}).`);
      if (mode === 'rateLimit') {
        result.textContent = Object.keys(data.headers).length
          ? JSON.stringify(data.headers, null, 2) : 'Endpoint did not return standard rate-limit headers.';
      } else if (mode === 'transcription') {
        result.textContent = data.text || '';
        if (data.text) showDownload(new Blob([data.text], { type: 'text/plain;charset=utf-8' }), 'transcript.txt', 'Download transcript');
      } else if (mode === 'image') renderImages(data.images);
      else if (mode === 'video') {
        renderVideo(data, input.base_url);
      }
      else if (live) renderLive(data);
      else render(data);
    }
    if (version === connectionVersion) status.textContent = streamWarning || (live ? 'Gemini Live turn complete.' : 'Complete');
  } catch (error) {
    if (version === connectionVersion) status.textContent = [streamWarning, error.message].filter(Boolean).join('\n');
  } finally {
    if (mode === 'chat' && version === connectionVersion) {
      const elapsed = Math.round(performance.now() - startedAt);
      usage.textContent = `Model ${model} · ${elapsed} ms · Input tokens ${counts.input ?? 'Unavailable'} · Output tokens ${counts.output ?? 'Unavailable'} · Total tokens ${counts.total ?? 'Unavailable'}`;
    }
    requestPending = false;
    updateSubmit();
  }
});
