//! Route continuous microphone input before it can steer a task or trigger a local action.
//! Only explicit address is reliable on an unfinished transcript. Natural requests
//! without a name are evaluated at the end of the utterance.
fn words(raw: &str) -> String {
    raw.split(|c: char| !c.is_alphanumeric() && !matches!(c, '\'' | '’'))
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
        .replace('’', "'")
}

pub fn addressed(raw: &str) -> bool {
    payload(&words(raw)).is_some()
}

pub fn follow_up(raw: &str) -> bool {
    let line = words(raw);
    [
        "actually ",
        "i meant ",
        "i mean ",
        "i said ",
        "no ",
        "wait ",
        "rather ",
        "instead ",
        "also ",
        "then ",
        "and ",
        "but ",
        "with ",
        "plus ",
        "except ",
        "one more thing ",
        "make it ",
        "make that ",
        "change it ",
        "use ",
        "add ",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix))
}

pub fn can_steer_early(raw: &str, active: bool) -> bool {
    let line = words(raw);
    if let Some(request) = payload(&line) {
        return request.split_whitespace().count() >= 2;
    }
    active
        && !side_conversation(raw)
        && (follow_up(raw)
            || imperative(&line)
            || ["can you ", "could you ", "please "]
                .iter()
                .any(|prefix| line.starts_with(prefix)))
}

fn imperative(line: &str) -> bool {
    [
        "open ", "launch ", "switch ", "go to ", "search ", "find ", "show ", "close ", "click ",
        "scroll ", "move ", "resize ", "draw ", "type ", "press ",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix))
}

/// A clear imperative can stream the first planned action. Ambiguous speech
/// waits for the full audience decision, even during a conversation.
pub fn direct_request(raw: &str) -> bool {
    imperative(&words(raw)) && !side_conversation(raw)
}

fn payload(clean: &str) -> Option<&str> {
    let mut rest = clean;
    while let Some(tail) = ["uh ", "um ", "hey ", "ok ", "okay ", "hi ", "hello ", "yo "]
        .iter()
        .find_map(|prefix| rest.strip_prefix(prefix))
    {
        rest = tail;
    }
    ["skydive", "sky dive", "bua dive", "buadive", "dive"]
        .iter()
        .find_map(|name| {
            let tail = rest.strip_prefix(name)?;
            if tail.is_empty() {
                Some("")
            } else {
                tail.strip_prefix(' ')
            }
        })
}

pub fn side_conversation(raw: &str) -> bool {
    if addressed(raw) {
        return false;
    }
    let text = words(raw);
    let mut line = text.as_str();
    while let Some(tail) = [
        "uh ",
        "um ",
        "yeah ",
        "well ",
        "so ",
        "like ",
        "and ",
        "but ",
        "then ",
        "actually ",
        "also ",
        "no ",
        "wait ",
        "okay ",
        "ok ",
    ]
    .iter()
    .find_map(|prefix| line.strip_prefix(prefix))
    {
        line = tail;
    }
    // A report, quotation, or a request directed at another person can
    // contain a perfectly valid desktop command.
    let starts = |prefix: &str| {
        line == prefix
            || line
                .strip_prefix(prefix)
                .is_some_and(|s| s.starts_with(' '))
    };
    if [
        "i was saying",
        "i told",
        "he said",
        "she said",
        "they said",
        "he told",
        "she told",
        "they told",
        "we were",
        "i'm talking to",
        "i am talking to",
        "are you coming",
        "how was your",
        "how are you doing",
        "what are you doing tonight",
        "see you",
        "i'll call",
        "call you back",
        "nice to meet you",
        "talk to you",
        "pass me",
        "can you pass me",
        "can you hear me on the call",
        "mom",
        "mum",
        "dad",
        "honey",
        "babe",
        "bro",
        "dude",
    ]
    .iter()
    .any(|s| starts(s))
    {
        return true;
    }
    if follow_up(raw) {
        return false;
    }
    // Do not mistake a noun in dictated text or a search string for an addressee.
    let Some((first, rest)) = line.split_once(' ') else {
        return false;
    };
    let other = if matches!(first, "hey" | "hi" | "hello") {
        rest
    } else if raw.split_once(',').is_some_and(|(s, _)| words(s) == first)
        && !matches!(
            first,
            "okay"
                | "ok"
                | "please"
                | "actually"
                | "now"
                | "wait"
                | "no"
                | "yes"
                | "then"
                | "next"
                | "first"
                | "instead"
                | "sure"
        )
    {
        line
    } else {
        return false;
    };
    let name = other.split_whitespace().next().unwrap_or("");
    !matches!(
        name,
        "can"
            | "could"
            | "would"
            | "will"
            | "please"
            | "what"
            | "how"
            | "why"
            | "where"
            | "when"
            | "who"
            | "is"
            | "do"
            | "show"
            | "open"
            | "go"
            | "find"
            | "play"
            | "switch"
            | "close"
            | "start"
            | "stop"
            | "click"
            | "type"
            | "search"
            | "move"
            | "resize"
            | "launch"
            | "tell"
            | "help"
            | "set"
            | "turn"
            | "write"
            | "read"
            | "explain"
            | "take"
            | "scroll"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speech_routing() {
        for s in [
            "Hey Sam, open the window",
            "I told him to click send",
            "And I told him to open mail",
            "No, Mom, can you pass me the salt?",
            "Actually, he said close it",
            "Sarah, could you open Firefox?",
            "Yeah, she said close it",
            "Can you pass me the salt?",
            "Dad, look at that",
        ] {
            assert!(side_conversation(s), "{s}");
            assert!(!can_steer_early(s, true), "{s}");
        }
        for s in [
            "Can you open Firefox?",
            "Open a terminal",
            "Hey, what time is it?",
            "Type 'hey Sam, please call'",
            "Hey Skydive",
            "Okay, close it",
            "Switch to workspace three",
            "Hey BUA Dive, help",
            "Search for she said",
            "Go back",
        ] {
            assert!(!side_conversation(s), "{s}");
        }
        for text in [
            "Actually, make it blue",
            "I said red",
            "Also, open mail",
            "and add a header",
            "No, the second one",
            "With, uh, two tabs",
            "Open the first link",
        ] {
            assert!(can_steer_early(text, true), "{text}");
        }
        assert!(!can_steer_early("I told him to open mail", true));
        assert!(direct_request("Draw me a two-story house."));
        assert!(!direct_request("Could you grab my bag?"));
        assert!(!direct_request("I told him to scroll down."));
        assert!(addressed("Uh, hey Sky Dive!"));
        assert!(!addressed("We talked about Skydive"));
        assert!(!can_steer_early("Okay, Skydive. Star.", true));
        assert!(!can_steer_early("Hey Sky Dive, stop", true));
        assert!(!can_steer_early("Open the first link", false));
        assert!(can_steer_early("Hey Skydive, open Firefox", false));
    }
}
