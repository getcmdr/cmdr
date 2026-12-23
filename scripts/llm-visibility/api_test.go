package main

import (
	"reflect"
	"testing"
)

func TestAddAnthropicJoinsTextAndCitationsAcrossAPause(t *testing.T) {
	var r Reply
	first := `{"content":[{"type":"text","text":"Try "},{"type":"server_tool_use","name":"web_search"}],"stop_reason":"pause_turn","usage":{"input_tokens":3,"output_tokens":2,"server_tool_use":{"web_search_requests":1}}}`
	second := `{"content":[{"type":"text","text":"this.","citations":[{"url":"https://example.com/a"},{"url":"https://example.com/a"}]}],"stop_reason":"end_turn","usage":{"input_tokens":4,"output_tokens":5}}`
	for _, raw := range []string{first, second} {
		if _, err := r.addAnthropic([]byte(raw)); err != nil {
			t.Fatal(err)
		}
	}
	want := Reply{Text: "Try this.", StopReason: "end_turn", Cited: []string{"https://example.com/a"}, Searches: 1, InputTokens: 7, OutputTokens: 7}
	if !reflect.DeepEqual(r, want) {
		t.Errorf("got %+v, want %+v", r, want)
	}
}

func TestParseOpenRouter(t *testing.T) {
	r, err := parseOpenRouter([]byte(`{"choices":[{"finish_reason":"stop","message":{"content":"Hi","annotations":[{"url_citation":{"url":"https://example.com"}}]}}],"usage":{"prompt_tokens":1,"completion_tokens":2,"cost":0.5}}`))
	if err != nil {
		t.Fatal(err)
	}
	want := Reply{Text: "Hi", StopReason: "stop", Cited: []string{"https://example.com"}, CostUSD: 0.5, InputTokens: 1, OutputTokens: 2}
	if !reflect.DeepEqual(r, want) {
		t.Errorf("got %+v, want %+v", r, want)
	}
}

func TestAnEmptyAnswerIsAFailure(t *testing.T) {
	if _, err := parseOpenRouter([]byte(`{"choices":[{"finish_reason":"length","message":{"content":""}}]}`)); err == nil {
		t.Error("an empty answer has to count as a failed call")
	}
}

func TestEffectiveStatusReadsAnInBandError(t *testing.T) {
	if got := effectiveStatus(200, []byte(`{"error":{"code":429}}`)); got != 429 {
		t.Errorf("got %d, want 429", got)
	}
	if got := effectiveStatus(200, []byte(`{"choices":[]}`)); got != 200 {
		t.Errorf("got %d, want 200", got)
	}
}
