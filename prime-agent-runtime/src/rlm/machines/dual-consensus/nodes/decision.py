def tally(inputs):
    opus, challenger = inputs["opus"], inputs["challenger"]
    for vote in (opus, challenger):
        if type(vote["approve"]) is not bool or not isinstance(vote["reason"], str) or not vote["reason"].strip():
            raise ValueError("Each vote requires a boolean and a reason.")
    feedback = "\n".join(
        [
            inputs["candidate"],
            f"Opus ({opus['approve']}): {opus['reason']}",
            f"Challenger ({challenger['approve']}): {challenger['reason']}",
        ]
    )
    return {"agreed": opus["approve"] and challenger["approve"], "feedback": feedback}


def publish(inputs):
    return {"decision": inputs["decision"]}
