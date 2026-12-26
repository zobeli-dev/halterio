//! Answer an agent's question two ways (IM40): the session gets one answer
//! through the question panel as usual, and a fork of the session, made at
//! the turn's user message with `ForkChatAt`, gets the other. The fork's
//! harness never saw the question as a pending one (the fork copies the
//! question resolved), so its first message says what was asked and how it
//! is answered here: [`fork_prompt`].

use crate::UserInputQuestion;

/// The fork's first message: the question as the agent asked it, the answer
/// this copy goes with, and what the copy is for.
pub fn fork_prompt(question: &UserInputQuestion, answer: &str) -> String {
    let asked = question.question.trim();
    let answer = answer.trim();
    format!(
        "You asked me: \u{201c}{asked}\u{201d}\n\n\
         My answer here: {answer}\n\n\
         This session is a copy made to try this answer. The original session \
         continues with a different one, so work only from this answer. Carry on \
         from where you asked."
    )
}

/// Whether the question panel offers a second answer for `questions`: one
/// question, one pick from two or more options. Several questions or a
/// multiple choice have no single "other answer" to fork with.
pub fn offers_second_answer(questions: &[UserInputQuestion]) -> bool {
    match questions {
        [question] => !question.multi_select && question.options.len() >= 2,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(options: &[&str], multi: bool) -> UserInputQuestion {
        UserInputQuestion {
            id: "q1".into(),
            header: "Storage".into(),
            question: "Which database should I use?".into(),
            options: options.iter().map(|o| (*o).to_string()).collect(),
            multi_select: multi,
            prefill: None,
            multiline: false,
            option_details: Vec::new(),
        }
    }

    #[test]
    fn the_prompt_quotes_the_question_and_gives_the_answer() {
        let prompt = fork_prompt(&question(&["Postgres", "SQLite"], false), " SQLite ");
        assert!(prompt.starts_with("You asked me: \u{201c}Which database should I use?\u{201d}"));
        assert!(prompt.contains("My answer here: SQLite\n"));
    }

    #[test]
    fn only_one_single_choice_question_with_two_options_offers_it() {
        assert!(offers_second_answer(&[question(&["a", "b"], false)]));
        assert!(!offers_second_answer(&[question(&["a"], false)]));
        assert!(!offers_second_answer(&[question(&["a", "b"], true)]));
        assert!(!offers_second_answer(&[
            question(&["a", "b"], false),
            question(&["c", "d"], false)
        ]));
        assert!(!offers_second_answer(&[]));
    }
}
