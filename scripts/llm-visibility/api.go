package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"slices"
	"strings"
	"time"
)

const (
	anthropicURL  = "https://api.anthropic.com/v1/messages"
	openRouterURL = "https://openrouter.ai/api/v1/chat/completions"
	maxTokens     = 8000
	maxAttempts   = 4
	// A paused Claude search turn is resumed at most this often.
	maxResumes = 5
)

// Reply is what one model said to one prompt.
type Reply struct {
	Text       string   `json:"text"`
	StopReason string   `json:"stopReason"`
	Cited      []string `json:"cited,omitempty"`
	Searches   int      `json:"searches,omitempty"`
	// CostUSD is what OpenRouter billed. Anthropic's API reports tokens only.
	CostUSD      float64 `json:"costUsd,omitempty"`
	InputTokens  int     `json:"inputTokens"`
	OutputTokens int     `json:"outputTokens"`
}

var client = &http.Client{Timeout: 5 * time.Minute}

func ask(m Model, key, prompt, mode string) (Reply, error) {
	if m.API == "anthropic" {
		return askAnthropic(m, key, prompt, mode)
	}
	return askOpenRouter(m, key, prompt, mode)
}

func askAnthropic(m Model, key, prompt, mode string) (Reply, error) {
	messages := []any{map[string]any{"role": "user", "content": prompt}}
	body := map[string]any{"model": m.ID, "max_tokens": maxTokens}
	if mode == modeSearch {
		// `direct` keeps searches out of the code sandbox, where some fail and none return citations (seen 2026-12-23).
		body["tools"] = []any{map[string]any{
			"type": "web_search_20260318", "name": "web_search", "max_uses": 8, "allowed_callers": []string{"direct"},
		}}
	}
	headers := map[string]string{"x-api-key": key, "anthropic-version": "2023-06-01"}

	var reply Reply
	for range maxResumes {
		body["messages"] = messages
		raw, err := post(anthropicURL, headers, body)
		if err != nil {
			return Reply{}, err
		}
		content, err := reply.addAnthropic(raw)
		if err != nil {
			return Reply{}, err
		}
		if reply.StopReason != "pause_turn" {
			break
		}
		messages = append(messages, map[string]any{"role": "assistant", "content": content})
	}
	return reply.checked()
}

// addAnthropic folds one Messages API response into the reply and returns its content for a resume.
func (r *Reply) addAnthropic(raw []byte) (json.RawMessage, error) {
	var res struct {
		Content    json.RawMessage `json:"content"`
		StopReason string          `json:"stop_reason"`
		Usage      struct {
			InputTokens   int `json:"input_tokens"`
			OutputTokens  int `json:"output_tokens"`
			ServerToolUse struct {
				WebSearchRequests int `json:"web_search_requests"`
			} `json:"server_tool_use"`
		} `json:"usage"`
	}
	if err := json.Unmarshal(raw, &res); err != nil {
		return nil, err
	}
	var blocks []struct {
		Type      string `json:"type"`
		Text      string `json:"text"`
		Citations []struct {
			URL string `json:"url"`
		} `json:"citations"`
	}
	if err := json.Unmarshal(res.Content, &blocks); err != nil {
		return nil, err
	}
	for _, b := range blocks {
		if b.Type != "text" {
			continue
		}
		r.Text += b.Text
		for _, c := range b.Citations {
			r.cite(c.URL)
		}
	}
	r.StopReason = res.StopReason
	r.InputTokens += res.Usage.InputTokens
	r.OutputTokens += res.Usage.OutputTokens
	r.Searches += res.Usage.ServerToolUse.WebSearchRequests
	return res.Content, nil
}

// webPlugin picks the search each vendor's own chat app uses, where OpenRouter offers it with citations.
// Perplexity always searches by itself. Gemini's native search returns no citations and bills up to eight
// searches per answer (verified 2026-12-23), so it gets OpenRouter's default engine, like vendors with none.
func webPlugin(modelID string) map[string]any {
	vendor, _, _ := strings.Cut(modelID, "/")
	switch vendor {
	case "perplexity":
		return nil
	case "openai", "x-ai":
		return map[string]any{"id": "web", "engine": "native"}
	default:
		return map[string]any{"id": "web"}
	}
}

func askOpenRouter(m Model, key, prompt, mode string) (Reply, error) {
	body := map[string]any{
		"model":      m.ID,
		"max_tokens": maxTokens,
		"messages":   []any{map[string]any{"role": "user", "content": prompt}},
	}
	if mode == modeSearch {
		if plugin := webPlugin(m.ID); plugin != nil {
			body["plugins"] = []any{plugin}
		}
	}
	raw, err := post(openRouterURL, map[string]string{"Authorization": "Bearer " + key}, body)
	if err != nil {
		return Reply{}, err
	}
	return parseOpenRouter(raw)
}

func parseOpenRouter(raw []byte) (Reply, error) {
	var res struct {
		Choices []struct {
			FinishReason string `json:"finish_reason"`
			Message      struct {
				Content     string `json:"content"`
				Annotations []struct {
					URLCitation struct {
						URL string `json:"url"`
					} `json:"url_citation"`
				} `json:"annotations"`
			} `json:"message"`
		} `json:"choices"`
		Usage struct {
			PromptTokens     int     `json:"prompt_tokens"`
			CompletionTokens int     `json:"completion_tokens"`
			Cost             float64 `json:"cost"`
			ServerToolUse    struct {
				WebSearchRequests int `json:"web_search_requests"`
			} `json:"server_tool_use_details"`
		} `json:"usage"`
	}
	if err := json.Unmarshal(raw, &res); err != nil {
		return Reply{}, err
	}
	if len(res.Choices) == 0 {
		return Reply{}, fmt.Errorf("no choices in the response: %.300s", raw)
	}
	c := res.Choices[0]
	r := Reply{
		Text: c.Message.Content, StopReason: c.FinishReason, CostUSD: res.Usage.Cost,
		InputTokens: res.Usage.PromptTokens, OutputTokens: res.Usage.CompletionTokens,
		Searches: res.Usage.ServerToolUse.WebSearchRequests,
	}
	for _, a := range c.Message.Annotations {
		r.cite(a.URLCitation.URL)
	}
	return r.checked()
}

func (r *Reply) cite(url string) {
	if url != "" && !slices.Contains(r.Cited, url) {
		r.Cited = append(r.Cited, url)
	}
}

// checked refuses an empty answer, which would otherwise count as "Cmdr not mentioned".
func (r Reply) checked() (Reply, error) {
	if strings.TrimSpace(r.Text) == "" {
		return Reply{}, fmt.Errorf("empty answer (stop reason %q)", r.StopReason)
	}
	return r, nil
}

// post retries rate limits and server trouble. OpenRouter can report either inside an HTTP 200 body.
func post(url string, headers map[string]string, body any) ([]byte, error) {
	payload, err := json.Marshal(body)
	if err != nil {
		return nil, err
	}
	var last error
	for attempt := range maxAttempts {
		if attempt > 0 {
			time.Sleep(time.Duration(5<<attempt) * time.Second)
		}
		raw, status, err := postOnce(url, headers, payload)
		if err != nil {
			last = err
			continue
		}
		if status == http.StatusOK {
			return raw, nil
		}
		last = fmt.Errorf("status %d: %.300s", status, raw)
		if status != http.StatusTooManyRequests && status < 500 {
			break
		}
	}
	return nil, last
}

func postOnce(url string, headers map[string]string, payload []byte) ([]byte, int, error) {
	req, err := http.NewRequest(http.MethodPost, url, bytes.NewReader(payload))
	if err != nil {
		return nil, 0, err
	}
	req.Header.Set("Content-Type", "application/json")
	for k, v := range headers {
		req.Header.Set(k, v)
	}
	res, err := client.Do(req)
	if err != nil || res == nil {
		return nil, 0, fmt.Errorf("no answer: %w", err)
	}
	defer func() { _ = res.Body.Close() }()
	raw, err := io.ReadAll(res.Body)
	if err != nil {
		return nil, 0, err
	}
	return raw, effectiveStatus(res.StatusCode, raw), nil
}

func effectiveStatus(status int, raw []byte) int {
	var inBand struct {
		Error struct {
			Code json.Number `json:"code"`
		} `json:"error"`
	}
	if status == http.StatusOK && json.Unmarshal(raw, &inBand) == nil {
		if code, err := inBand.Error.Code.Int64(); err == nil && code != 0 {
			return int(code)
		}
	}
	return status
}
